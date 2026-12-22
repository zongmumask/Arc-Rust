//! egui replacement for the old GPUI `PdfWindow` titlebar toolbar.
//!
//! This slice only draws the toolbar and leaves the content column to
//! `ReaderState`. Left/right panels are intentionally not rendered yet.

use egui::{Button, Context, Id, IdSalt, Image, Pos2, Rect, Response, TextureHandle, Ui, Vec2};
use std::collections::HashMap;
use crate::icons::white_icon;
use crate::theme::TOOLBAR_ICON_SIZE;

const HOME_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_home.svg");
const SIDEBAR_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_sidebar.svg");
const AI_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_ai.svg");
const CHEVRON_SVG: &[u8] = include_bytes!("../../../assets/svg/arrow_down.svg");
const SHARE_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_share.svg");
const MARKUP_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");
const EDIT_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_edit.svg");
const FILL_SIGN_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_fillsign.svg");
const PAGES_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_pages.svg");
const TOOLS_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_tools.svg");

/// Uniform toolbar button height so every item shares the same centre line.
const TOOLBAR_BUTTON_HEIGHT: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkMode {
    Read,
    Markup,
    Edit,
    FillSign,
    Pages,
    Tools,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfToolbarAction {
    Home,
    ToggleSidebar,
    ToggleAi,
    SetWorkMode(WorkMode),
    ShowInFinder,
    Save,
    Share,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Icon {
    Home,
    Sidebar,
    Ai,
    Chevron,
    Share,
    Markup,
    Edit,
    FillSign,
    Pages,
    Tools,
}

pub struct PdfIcons {
    textures: HashMap<Icon, TextureHandle>,
}

impl PdfIcons {
    pub fn new(ctx: &Context) -> Self {
        let mut textures = HashMap::new();
        for (icon, bytes, name) in [
            (Icon::Home, HOME_SVG, "pdf_home"),
            (Icon::Sidebar, SIDEBAR_SVG, "pdf_sidebar"),
            (Icon::Ai, AI_SVG, "pdf_ai"),
            (Icon::Chevron, CHEVRON_SVG, "pdf_chevron"),
            (Icon::Share, SHARE_SVG, "pdf_share"),
            (Icon::Markup, MARKUP_SVG, "pdf_markup"),
            (Icon::Edit, EDIT_SVG, "pdf_edit"),
            (Icon::FillSign, FILL_SIGN_SVG, "pdf_fillsign"),
            (Icon::Pages, PAGES_SVG, "pdf_pages"),
            (Icon::Tools, TOOLS_SVG, "pdf_tools"),
        ] {
            if let Some(texture) = white_icon(ctx, bytes, name, TOOLBAR_ICON_SIZE) {
                textures.insert(icon, texture);
            }
        }
        Self { textures }
    }
}


fn icon_button(
    icons: &PdfIcons,
    ui: &mut Ui,
    icon: Icon,
    hover: &str,
    selected: bool,
) -> Response {
    let Some(texture) = icons.textures.get(&icon) else {
        return ui.button(hover);
    };
    let color = if selected {
        ui.visuals().widgets.active.text_color()
    } else {
        ui.visuals().text_color()
    };
    let image = Image::new(texture)
        .fit_to_exact_size(Vec2::splat(TOOLBAR_ICON_SIZE))
        .tint(color);
    ui.add(
        Button::new(image)
            .frame(false)
            .min_size(Vec2::new(20.0, TOOLBAR_BUTTON_HEIGHT)),
    )
    .on_hover_text(hover)
}

pub struct PdfToolbarOutput {
    pub action: Option<PdfToolbarAction>,
    /// Blank titlebar regions safe for drag / double-click zoom.
    pub blank_rects: Vec<Rect>,
}

/// Draw the PDF document toolbar into the 52pt native titlebar row.
pub fn toolbar(
    ui: &mut Ui,
    icons: &PdfIcons,
    title: &str,
    sidebar_open: bool,
    work_mode: WorkMode,
    left_inset: f32,
) -> PdfToolbarOutput {
    let mut action = None;
    let toolbar_rect = ui.max_rect();

    // Comment → Tools is one group, centred on the toolbar itself. It must
    // not depend on how wide the adaptive title has become.
    let group_width = 5.0 * 18.0 + 4.0 * 8.0;
    let group_rect = Rect::from_center_size(
        Pos2::new(toolbar_rect.center().x, toolbar_rect.center().y),
        Vec2::new(group_width, toolbar_rect.height()),
    );

    // Adaptive title: grow until just before the centred work-mode group,
    // matching the old GPUI toolbar where long filenames stay readable.
    let title_start = toolbar_rect.min.x + left_inset + 18.0 * 3.0 + 8.0 * 4.0;
    let title_width = (group_rect.min.x - 12.0 - title_start).max(80.0);

    let mut title_rect = Rect::NOTHING;
    let mut share_rect = Rect::NOTHING;
    ui.horizontal(|ui| {
        ui.add_space(left_inset);
        icon_button(icons, ui, Icon::Sidebar, "Toggle Navigator (⌘⌥B)", sidebar_open)
            .clicked()
            .then(|| action = Some(PdfToolbarAction::ToggleSidebar));
        ui.add_space(8.0);
        icon_button(icons, ui, Icon::Ai, "Toggle AI Chat", false)
            .clicked()
            .then(|| action = Some(PdfToolbarAction::ToggleAi));
        ui.add_space(8.0);
        icon_button(icons, ui, Icon::Home, "Show Library", false)
            .clicked()
            .then(|| action = Some(PdfToolbarAction::Home));
        ui.add_space(8.0);

        title_rect = ui
            .allocate_ui_with_layout(
                Vec2::new(title_width, toolbar_rect.height()),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    let title_button = Button::new(title.to_owned())
                        .truncate()
                        .min_size(Vec2::new(title_width, TOOLBAR_BUTTON_HEIGHT));
                    let menu = egui::menu::MenuButton::from_button(title_button);
                    let response = menu
                        .ui(ui, |ui| {
                            if ui.button("Show in Finder").clicked() {
                                action = Some(PdfToolbarAction::ShowInFinder);
                            }
                            if ui.button("Save").clicked() {
                                action = Some(PdfToolbarAction::Save);
                            }
                            ui.add_disabled_menu_item("Save As…");
                            ui.add_disabled_menu_item("Print…");
                            ui.add_disabled_menu_item("Share");
                        })
                        .0;
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                },
        )
        .response
        .rect;

        ui.add_space(ui.available_width().max(0.0));
        let share_response = icon_button(icons, ui, Icon::Share, "Share", false);
        if share_response.clicked() {
            action = Some(PdfToolbarAction::Share);
        }
        share_rect = share_response.rect;
    });

    let modes = [
        (Icon::Markup, WorkMode::Markup, "Comment"),
        (Icon::Edit, WorkMode::Edit, "Edit"),
        (Icon::FillSign, WorkMode::FillSign, "Fill & Sign"),
        (Icon::Pages, WorkMode::Pages, "Pages"),
        (Icon::Tools, WorkMode::Tools, "Tools"),
    ];
    let group_action = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(group_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                let mut group_action = None;
                for (index, (icon, mode, hover)) in modes.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(8.0);
                    }
                    if icon_button(icons, ui, *icon, hover, work_mode == *mode).clicked() {
                        group_action = Some(PdfToolbarAction::SetWorkMode(*mode));
                    }
                }
                group_action
            },
        )
        .inner;
    if group_action.is_some() {
        action = group_action;
    }

    // Keep a stable id for the centred group so hover highlights do not jump.
    ui.interact(
        group_rect,
        Id::unique(IdSalt::new("pdf-workmode-group")),
        egui::Sense::hover(),
    );

    // Only the horizontal gaps between real controls are safe for the shared
    // titlebar drag / double-click zoom gesture.
    let mut blank_rects = Vec::new();
    let mut push_blank = |start: f32, end: f32| {
        if end - start > 4.0 {
            blank_rects.push(Rect::from_min_max(
                Pos2::new(start, toolbar_rect.min.y),
                Pos2::new(end, toolbar_rect.max.y),
            ));
        }
    };
    if title_rect != Rect::NOTHING {
        push_blank(title_rect.max.x, group_rect.min.x);
    }
    if share_rect != Rect::NOTHING {
        push_blank(group_rect.max.x, share_rect.min.x);
        push_blank(share_rect.max.x, toolbar_rect.max.x);
    }

    PdfToolbarOutput { action, blank_rects }
}

trait DisabledMenuItem {
    fn add_disabled_menu_item(&mut self, label: &str);
}

impl DisabledMenuItem for Ui {
    fn add_disabled_menu_item(&mut self, label: &str) {
        self.add_enabled(false, egui::Button::new(label).frame(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_exposes_blank_titlebar_rects() {
        let ctx = Context::default();
        let icons = PdfIcons::new(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 52.0))),
            ..Default::default()
        };
        let mut result = None;
        let mut output = ctx.run_ui(raw, |ui| {
            result = Some(toolbar(ui, &icons, "sample.pdf", false, WorkMode::Read, 92.0));
        });
        output.textures_delta.clear();
        let result = result.expect("toolbar ran");
        assert!(!result.blank_rects.is_empty());
        assert!(result.blank_rects.iter().any(|rect| rect.width() > 100.0));
    }
}
