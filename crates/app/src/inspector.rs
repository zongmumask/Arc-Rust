//! egui replacement for the old GPUI right inspector and its format panels.

use egui::{Color32, Context, Image, Response, TextureHandle, Ui, Vec2};
use std::collections::HashMap;
use crate::icons::white_icon;
use crate::theme::TOOLBAR_ICON_SIZE;

pub(crate) const INSPECTOR_MIN: f32 = 240.0;
pub(crate) const INSPECTOR_MAX: f32 = 480.0;
const INSPECTOR_WIDTH: f32 = 320.0;

macro_rules! tf {
    ($n:literal) => {
        include_bytes!(concat!("../../../assets/svg/tf_", $n, ".svg"))
    };
}

const TF_ICONS: [&[u8]; 15] = [
    tf!("align_left"),
    tf!("align_center"),
    tf!("align_right"),
    tf!("align_justify"),
    tf!("bold"),
    tf!("italic"),
    tf!("superscript"),
    tf!("subscript"),
    tf!("line_spacing"),
    tf!("paragraph_after"),
    tf!("character_spacing"),
    tf!("bring_to_front"),
    tf!("bring_forward"),
    tf!("send_backward"),
    tf!("send_to_back"),
];

const IMAGE_ICONS: [(&str, &[u8]); 11] = [
    ("rotate_ccw", include_bytes!("../../../assets/svg/image_rotate_ccw.svg")),
    ("rotate_cw", include_bytes!("../../../assets/svg/rotate_clockwise.svg")),
    ("flip_h", include_bytes!("../../../assets/svg/image_flip_horizontal.svg")),
    ("flip_v", include_bytes!("../../../assets/svg/image_flip_vertical.svg")),
    ("front", include_bytes!("../../../assets/svg/bring_to_front.svg")),
    ("forward", include_bytes!("../../../assets/svg/bring_forward.svg")),
    ("backward", include_bytes!("../../../assets/svg/send_backward.svg")),
    ("back", include_bytes!("../../../assets/svg/send_to_back.svg")),
    ("crop", include_bytes!("../../../assets/svg/edit_crop.svg")),
    ("delete", include_bytes!("../../../assets/svg/delete.svg")),
    ("copy", include_bytes!("../../../assets/svg/copy.svg")),
];

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorPanel {
    Text,
    Image,
    Vector,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkMode {
    Page,
    Web,
}

#[derive(Clone, Debug)]
pub struct TextFormatState {
    pub font_name: String,
    pub font_size: f32,
    pub alignment: Alignment,
    pub bold: bool,
    pub italic: bool,
    pub superscript: bool,
    pub subscript: bool,
    pub line_spacing: f32,
    pub paragraph_after: f32,
    pub character_spacing: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alignment {
    Left,
    Center,
    Right,
    Justify,
}

impl Default for TextFormatState {
    fn default() -> Self {
        Self {
            font_name: "Helvetica".to_owned(),
            font_size: 12.0,
            alignment: Alignment::Left,
            bold: false,
            italic: false,
            superscript: false,
            subscript: false,
            line_spacing: 1.0,
            paragraph_after: 0.0,
            character_spacing: 0.0,
        }
    }
}

struct IconSet(HashMap<String, TextureHandle>);

impl IconSet {
    fn new(ctx: &Context) -> Self {
        let mut textures = HashMap::new();
        for (index, bytes) in TF_ICONS.iter().enumerate() {
            if let Some(texture) = white_icon(ctx, bytes, &format!("inspector_tf_{index}"), TOOLBAR_ICON_SIZE) {
                textures.insert(format!("tf_{}", index + 1), texture);
            }
        }
        for (name, bytes) in IMAGE_ICONS {
            if let Some(texture) = white_icon(ctx, bytes, &format!("inspector_img_{name}"), TOOLBAR_ICON_SIZE) {
                textures.insert((*name).to_owned(), texture);
            }
        }
        Self(textures)
    }

    fn button(
        &self,
        ui: &mut Ui,
        name: &str,
        hover: &str,
        active: bool,
    ) -> Response {
        let Some(texture) = self.0.get(name) else {
            return ui.button(hover);
        };
        let color = if active {
            Color32::WHITE
        } else {
            ui.visuals().text_color()
        };
        let image = Image::new(texture)
            .fit_to_exact_size(Vec2::splat(TOOLBAR_ICON_SIZE))
            .tint(color);
        ui.add(
            egui::Button::new(image)
                .min_size(Vec2::new(40.0, 26.0))
                .selected(active),
        )
        .on_hover_text(hover)
    }
}


pub struct InspectorState {
    open: bool,
    width: f32,
    dragging: bool,
    anim: crate::window_chrome::SidebarAnimation,
    panel: InspectorPanel,
    icons: Option<IconSet>,
    pub text: TextFormatState,
    pub pending_format: Option<crate::edit_session::TextFormatChange>,
    pub pending_object_action: Option<crate::edit_objects::ObjectAction>,
    image_width: f32,
    image_height: f32,
    aspect_locked: bool,
    link_mode: LinkMode,
    pub link_url: String,
    pub link_page: String,
}

impl Default for InspectorState {
    fn default() -> Self {
        Self {
            open: false,
            width: INSPECTOR_WIDTH,
            dragging: false,
            anim: Default::default(),
            panel: InspectorPanel::Text,
            icons: None,
            text: TextFormatState::default(),
            pending_format: None,
            pending_object_action: None,
            image_width: 320.0,
            image_height: 240.0,
            aspect_locked: true,
            link_mode: LinkMode::Page,
            link_url: String::new(),
            link_page: "1".to_owned(),
        }
    }
}

impl InspectorState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn width(&self) -> f32 {
        if self.open {
            self.width.clamp(INSPECTOR_MIN, INSPECTOR_MAX)
        } else {
            0.0
        }
    }

    /// Rendered width, easing to/from zero when toggling the inspector.
    pub fn animated_width(&mut self, ctx: &egui::Context) -> f32 {
        if self.dragging {
            self.anim.snap(self.width());
            return self.width();
        }
        self.anim.width(ctx, self.width())
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width.clamp(INSPECTOR_MIN, INSPECTOR_MAX);
    }

    pub fn set_dragging(&mut self, dragging: bool) {
        self.dragging = dragging;
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn open(&mut self, panel: InspectorPanel) {
        self.panel = panel;
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let icons = self.icons.take().unwrap_or_else(|| IconSet::new(&ctx));

        // Old GPUI renders only the format panel body: 16pt horizontal/top
        // padding, 12pt section gaps, no title row or tab strip.
        let content_rect = ui.max_rect().shrink2(Vec2::new(16.0, 16.0));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(content_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;
                crate::scrollbar::ArcScrollArea::vertical()
                    .id_salt("pdf_inspector")
                    .show(ui, |ui| match self.panel {
                        InspectorPanel::Text => self.text_panel(ui, &icons),
                        InspectorPanel::Image => self.image_panel(ui, &icons),
                        InspectorPanel::Vector => self.vector_panel(ui),
                        InspectorPanel::Link => self.link_panel(ui),
                    });
            },
        );
        self.icons = Some(icons);
    }

    fn text_panel(&mut self, ui: &mut Ui, icons: &IconSet) {
        ui.label(egui::RichText::new("Format").size(12.0).weak());
        ui.horizontal(|ui| {
            let mut font_name = self.text.font_name.clone();
            ui.menu_button(font_name.clone(), |ui| {
                for name in ["Helvetica", "Times New Roman", "Courier", "Arial"] {
                    if ui.button(name).clicked() {
                        font_name = name.to_owned();
                    }
                }
            });
            if self.text.font_name != font_name {
                self.pending_format = Some(crate::edit_session::TextFormatChange::FontName(
                    font_name.clone(),
                ));
                self.text.font_name = font_name;
            }
            let old_size = self.text.font_size;
            stepper(ui, "font-size", &mut self.text.font_size, 6.0, 200.0, 1.0);
            if (self.text.font_size - old_size).abs() > 0.01 {
                self.pending_format = Some(crate::edit_session::TextFormatChange::FontSize(
                    self.text.font_size,
                ));
            }
        });

        ui.horizontal(|ui| {
            let colors = [
                Color32::BLACK,
                Color32::from_rgb(150, 0, 0),
                Color32::from_rgb(235, 70, 70),
                Color32::from_rgb(50, 150, 240),
                Color32::from_rgb(45, 190, 115),
                Color32::from_rgb(250, 190, 40),
                Color32::from_rgb(140, 90, 245),
            ];
            for (index, color) in colors.into_iter().enumerate() {
                ui.push_id(("tf-color", index), |ui| {
                    let rect = ui.available_rect_before_wrap();
                    let swatch = egui::Rect::from_min_size(rect.min, Vec2::splat(24.0));
                    ui.painter().circle_filled(swatch.center(), 11.0, color);
                    ui.advance_cursor_after_rect(swatch);
                });
            }
        });

        icon_row(self, ui, icons, &[
            ("tf_1", "Align left"), ("tf_2", "Align center"), ("tf_3", "Align right"), ("tf_4", "Justify"),
        ], |this, name| {
            this.text.alignment = match name {
                "tf_1" => Alignment::Left,
                "tf_2" => Alignment::Center,
                "tf_3" => Alignment::Right,
                _ => Alignment::Justify,
            };
        }, |this, name| match this.text.alignment {
            Alignment::Left => name == "tf_1",
            Alignment::Center => name == "tf_2",
            Alignment::Right => name == "tf_3",
            Alignment::Justify => name == "tf_4",
        });
        icon_row(self, ui, icons, &[
            ("tf_5", "Bold"), ("tf_6", "Italic"), ("tf_7", "Superscript"), ("tf_8", "Subscript"),
        ], |this, name| match name {
            "tf_5" => this.text.bold = !this.text.bold,
            "tf_6" => this.text.italic = !this.text.italic,
            "tf_7" => {
                this.text.superscript = !this.text.superscript;
                if this.text.superscript { this.text.subscript = false; }
            }
            _ => {
                this.text.subscript = !this.text.subscript;
                if this.text.subscript { this.text.superscript = false; }
            }
        }, |this, name| match name {
            "tf_5" => this.text.bold,
            "tf_6" => this.text.italic,
            "tf_7" => this.text.superscript,
            _ => this.text.subscript,
        });

        ui.separator();
        spacing_row(ui, icons, "Line Spacing", "tf_9", &mut self.text.line_spacing, 0.5, 10.0, 0.1);
        spacing_row(ui, icons, "Paragraph After", "tf_10", &mut self.text.paragraph_after, 0.0, 200.0, 1.0);
        spacing_row(ui, icons, "Character Spacing", "tf_11", &mut self.text.character_spacing, -100.0, 200.0, 0.1);

        ui.separator();
        ui.label(egui::RichText::new("Arrange Objects").size(12.0).weak());
        icon_row(self, ui, icons, &[
            ("tf_12", "Bring to front"), ("tf_13", "Bring forward"), ("tf_14", "Send backward"), ("tf_15", "Send to back"),
        ], |this, name| {
            this.pending_object_action = Some(match name {
                "tf_12" => crate::edit_objects::ObjectAction::BringToFront,
                "tf_13" => crate::edit_objects::ObjectAction::BringForward,
                "tf_14" => crate::edit_objects::ObjectAction::SendBackward,
                _ => crate::edit_objects::ObjectAction::SendToBack,
            });
        }, |_, _| false);
    }

    fn image_panel(&mut self, ui: &mut Ui, icons: &IconSet) {
        ui.label(egui::RichText::new("Object Size").size(12.0).weak());
        ui.horizontal(|ui| {
            stepper(ui, "image-width", &mut self.image_width, 1.0, 4096.0, 1.0);
            ui.label(":");
            stepper(ui, "image-height", &mut self.image_height, 1.0, 4096.0, 1.0);
            ui.add_space(ui.available_width().max(0.0));
            if ui.button(if self.aspect_locked { "🔒" } else { "🔓" }).clicked() {
                self.aspect_locked = !self.aspect_locked;
            }
        });
        ui.separator();
        ui.label(egui::RichText::new("Rotate & Flip").size(12.0).weak());
        icon_row(self, ui, icons, &[
            ("rotate_ccw", "Rotate counterclockwise"), ("rotate_cw", "Rotate clockwise"),
            ("flip_h", "Flip horizontal"), ("flip_v", "Flip vertical"),
        ], |this, name| {
            this.pending_object_action = Some(match name {
                "rotate_ccw" => crate::edit_objects::ObjectAction::RotateCcw,
                "rotate_cw" => crate::edit_objects::ObjectAction::RotateCw,
                "flip_h" => crate::edit_objects::ObjectAction::FlipHorizontal,
                _ => crate::edit_objects::ObjectAction::FlipVertical,
            });
        }, |_, _| false);
        ui.separator();
        ui.label(egui::RichText::new("Image Operations").size(12.0).weak());
        for (name, label) in [("crop", "Crop Image"), ("rotate_ccw", "Extract Image"), ("copy", "Replace Image"), ("delete", "Delete Image"), ("front", "Detach Image"), ("back", "Reattach Image")] {
            if icons.0.contains_key(name) {
                ui.horizontal(|ui| {
                    if IconSet::button(icons, ui, name, label, false).clicked() {
                        use crate::edit_objects::ObjectAction;
                        self.pending_object_action = Some(match name {
                            "rotate_ccw" => ObjectAction::ExtractImage,
                            "copy" => ObjectAction::ReplaceImage,
                            "delete" => ObjectAction::Delete,
                            "front" => ObjectAction::DetachImage,
                            "back" => ObjectAction::ReattachImage,
                            _ => ObjectAction::BringToFront,
                        });
                    }
                    ui.label(label);
                });
            }
        }
        ui.separator();
        ui.label(egui::RichText::new("Arrange Objects").size(12.0).weak());
        icon_row(self, ui, icons, &[
            ("front", "Bring to front"), ("forward", "Bring forward"),
            ("backward", "Send backward"), ("back", "Send to back"),
        ], |this, name| {
            use crate::edit_objects::ObjectAction;
            this.pending_object_action = Some(match name {
                "front" => ObjectAction::BringToFront,
                "forward" => ObjectAction::BringForward,
                "backward" => ObjectAction::SendBackward,
                _ => ObjectAction::SendToBack,
            });
        }, |_, _| false);
    }

    fn vector_panel(&mut self, ui: &mut Ui) {
        ui.label(egui::RichText::new("VECTOR FORMAT").size(12.0).weak());
        ui.label(egui::RichText::new("No vector object selected").weak());
    }

    fn link_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.selectable_label(self.link_mode == LinkMode::Page, "To Page").clicked() {
                self.link_mode = LinkMode::Page;
            }
            if ui.selectable_label(self.link_mode == LinkMode::Web, "Web Link").clicked() {
                self.link_mode = LinkMode::Web;
            }
        });
        match self.link_mode {
            LinkMode::Page => {
                ui.label("Page");
                ui.text_edit_singleline(&mut self.link_page);
            }
            LinkMode::Web => {
                ui.label("URL");
                ui.text_edit_singleline(&mut self.link_url);
            }
        }
        if ui.button("Apply").clicked() {
            self.pending_object_action = Some(crate::edit_objects::ObjectAction::ApplyLink);
        }
    }



}

fn stepper(
ui: &mut Ui,
    id: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
) {
    ui.push_id(id, |ui| {
        ui.add(egui::DragValue::new(value).range(min..=max).speed(step));
    });
}

fn spacing_row(
ui: &mut Ui,
icons: &IconSet,
    label: &str,
    icon: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
) {
    ui.horizontal(|ui| {
        let _ = IconSet::button(icons, ui, icon, label, false);
        ui.label(label);
        ui.add_space(ui.available_width().max(0.0) - 90.0);
        stepper(ui, label, value, min, max, step);
    });
}

fn icon_row(
    state: &mut InspectorState,
ui: &mut Ui,
icons: &IconSet,
    items: &[(&str, &str)],
mut on_click: impl FnMut(&mut InspectorState, &str),
mut is_active: impl FnMut(&InspectorState, &str) -> bool,
) {
    ui.horizontal(|ui| {
        for (name, hover) in items {
            let active = is_active(state, name);
            if IconSet::button(icons, ui, name, hover, active).clicked() {
                on_click(state, name);
            }
        }
    });
}
