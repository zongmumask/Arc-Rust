//! PDF document toolbar in the single Arc PDF window's titlebar row.
//!
//! This slice only draws the toolbar and leaves the content column to
//! `ReaderState`. Left/right panels are intentionally not rendered yet.

use egui::{Button, Context, Id, IdSalt, Image, Pos2, Rect, Response, TextureHandle, Ui, Vec2};
use std::collections::HashMap;

use crate::icons::white_icon;
use crate::theme::{accent_alpha, TOOLBAR_ICON_SIZE, TOOLBAR_ICON_TOP_INSET};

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
/// Hit-target width for the leading home and trailing share buttons (no visible border).
const END_BUTTON_WIDTH: f32 = 44.0;
const TITLE_WIDTH: f32 = 240.0;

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
        for (icon, bytes, name, size) in [
            (Icon::Home, HOME_SVG, "pdf_home", TOOLBAR_ICON_SIZE),
            (Icon::Sidebar, SIDEBAR_SVG, "pdf_sidebar", TOOLBAR_ICON_SIZE),
            (Icon::Ai, AI_SVG, "pdf_ai", TOOLBAR_ICON_SIZE),
            (Icon::Chevron, CHEVRON_SVG, "pdf_chevron", 12.0),
            (Icon::Share, SHARE_SVG, "pdf_share", TOOLBAR_ICON_SIZE),
            (Icon::Markup, MARKUP_SVG, "pdf_markup", TOOLBAR_ICON_SIZE),
            (Icon::Edit, EDIT_SVG, "pdf_edit", TOOLBAR_ICON_SIZE),
            (Icon::FillSign, FILL_SIGN_SVG, "pdf_fillsign", TOOLBAR_ICON_SIZE),
            (Icon::Pages, PAGES_SVG, "pdf_pages", TOOLBAR_ICON_SIZE),
            (Icon::Tools, TOOLS_SVG, "pdf_tools", TOOLBAR_ICON_SIZE),
        ] {
            if let Some(texture) = white_icon(ctx, bytes, name, size) {
                textures.insert(icon, texture);
            }
        }
        Self { textures }
    }
}

fn toolbar_hover_fill<T>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> T) -> T {
    let previous = ui.visuals().widgets.hovered.weak_bg_fill;
    ui.visuals_mut().widgets.hovered.weak_bg_fill = accent_alpha(38);
    let result = add(ui);
    ui.visuals_mut().widgets.hovered.weak_bg_fill = previous;
    result
}

fn icon_button_at(
    icons: &PdfIcons,
    ui: &mut Ui,
    icon: Icon,
    hover: &str,
    selected: bool,
    rect: Rect,
) -> Response {
    let response = toolbar_hover_fill(ui, |ui| {
        if let Some(texture) = icons.textures.get(&icon) {
            let color = if selected {
                ui.visuals().widgets.active.text_color()
            } else {
                ui.visuals().text_color()
            };
            let image = Image::new(texture)
                .fit_to_exact_size(Vec2::splat(TOOLBAR_ICON_SIZE))
                .tint(color);
            ui.put(rect, Button::new(image).frame(false).min_size(rect.size()))
        } else {
            ui.put(rect, Button::new(hover).frame(false).min_size(rect.size()))
        }
    });
    response.on_hover_text(hover)
}

fn icon_button(
    icons: &PdfIcons,
    ui: &mut Ui,
    icon: Icon,
    hover: &str,
    selected: bool,
) -> Response {
    let size = Vec2::new(20.0, TOOLBAR_BUTTON_HEIGHT);
    let (_, allocated) = ui.allocate_space(size);
    let response = toolbar_hover_fill(ui, |ui| {
        if let Some(texture) = icons.textures.get(&icon) {
            let color = if selected {
                ui.visuals().widgets.active.text_color()
            } else {
                ui.visuals().text_color()
            };
            let image = Image::new(texture)
                .fit_to_exact_size(Vec2::splat(TOOLBAR_ICON_SIZE))
                .tint(color);
            ui.put(allocated, Button::new(image).frame(false).min_size(size))
        } else {
            ui.put(allocated, Button::new(hover).frame(false).min_size(size))
        }
    });
    response.on_hover_text(hover)
}

pub struct PdfToolbarOutput {
    pub action: Option<PdfToolbarAction>,
    /// Blank titlebar regions safe for drag / double-click zoom.
    pub blank_rects: Vec<Rect>,
}

/// Draw the PDF document toolbar into the native titlebar row.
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
    let center_y = toolbar_rect.min.y + TOOLBAR_ICON_TOP_INSET + TOOLBAR_ICON_SIZE * 0.5;
    let top = center_y - TOOLBAR_BUTTON_HEIGHT * 0.5;
    let content_start = toolbar_rect.min.x + left_inset;

    let mut cursor_x = content_start;
    if !sidebar_open {
        let nav_rect = Rect::from_min_size(
            Pos2::new(cursor_x, top + 1.0),
            Vec2::new(TOOLBAR_ICON_SIZE, TOOLBAR_BUTTON_HEIGHT - 2.0),
        );
        if icon_button_at(icons, ui, Icon::Sidebar, "Show Sidebar (⌘⌥B)", false, nav_rect)
            .clicked()
        {
            action = Some(PdfToolbarAction::ToggleSidebar);
        }
        let ai_rect = nav_rect.translate(Vec2::new(28.0, 0.0));
        if icon_button_at(icons, ui, Icon::Ai, "Toggle AI Chat", false, ai_rect).clicked() {
            action = Some(PdfToolbarAction::ToggleAi);
        }
        cursor_x += 56.0 + 12.0;
    }

    let home_rect = Rect::from_min_size(
        Pos2::new(cursor_x, top),
        Vec2::new(END_BUTTON_WIDTH, TOOLBAR_BUTTON_HEIGHT),
    );
    let share_rect = Rect::from_min_size(
        Pos2::new(toolbar_rect.max.x - 16.0 - END_BUTTON_WIDTH, top),
        Vec2::new(END_BUTTON_WIDTH, TOOLBAR_BUTTON_HEIGHT),
    );

    // Comment → Tools is one group, centred on the content column.
    let group_width = 5.0 * 18.0 + 4.0 * 8.0;
    let group_center = (content_start + share_rect.min.x) * 0.5;
    let group_rect = Rect::from_center_size(
        Pos2::new(group_center, center_y),
        Vec2::new(group_width, TOOLBAR_BUTTON_HEIGHT),
    );

    // Compact file title: sit close to Home and never stretch to fill the gap
    // before the mode group.
    let title_start = home_rect.max.x + 4.0;
    let title_width = TITLE_WIDTH.min((group_rect.min.x - 12.0 - title_start).max(120.0));
    let title_rect = Rect::from_min_size(
        Pos2::new(title_start, top),
        Vec2::new(title_width, TOOLBAR_BUTTON_HEIGHT),
    );

    let inner_size = Vec2::splat(TOOLBAR_ICON_SIZE);
    let home_button_rect = Rect::from_center_size(home_rect.center(), inner_size);
    if icon_button_at(icons, ui, Icon::Home, "Show Library", false, home_button_rect).clicked() {
        action = Some(PdfToolbarAction::Home);
    }

    let chevron = icons
        .textures
        .get(&Icon::Chevron)
        .map(|texture| {
            Image::new(texture)
                .fit_to_exact_size(Vec2::splat(12.0))
                .tint(ui.visuals().text_color())
        });
    let actual_title_rect = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(title_rect)
                .layout(
                    egui::Layout::left_to_right(egui::Align::Center)
                        .with_main_align(egui::Align::LEFT),
                ),
            |ui| {
                let title_height = Vec2::new(0.0, TOOLBAR_BUTTON_HEIGHT);
                let title_button = if let Some(chevron) = chevron {
                    Button::new((title.to_owned(), chevron))
                        .frame(false)
                        .truncate()
                        .min_size(title_height)
                } else {
                    Button::new(title.to_owned())
                        .frame(false)
                        .truncate()
                        .min_size(title_height)
                };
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
                response.rect
            },
        )
        .inner;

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

    let share_button_rect = Rect::from_center_size(share_rect.center(), inner_size);
    if icon_button_at(icons, ui, Icon::Share, "Share", false, share_button_rect).clicked() {
        action = Some(PdfToolbarAction::Share);
    }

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
    push_blank(actual_title_rect.max.x, group_rect.min.x);
    push_blank(group_rect.max.x, share_rect.min.x);
    push_blank(share_rect.max.x, toolbar_rect.max.x);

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
    fn icons_share_library_top_inset() {
        let ctx = Context::default();
        let icons = PdfIcons::new(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(1200.0, crate::theme::TITLEBAR_HEIGHT),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            let _ = toolbar(ui, &icons, "sample.pdf", false, WorkMode::Read, 104.0);
        });
        let icon_rects: Vec<Rect> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(r)
                    if r.rect.size() == Vec2::splat(TOOLBAR_ICON_SIZE)
                        && r.fill != egui::Color32::TRANSPARENT =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect();
        assert!(
            icon_rects.len() >= 8,
            "expected toolbar icons, got {}",
            icon_rects.len()
        );
        for rect in icon_rects {
            assert!(
                (rect.min.y - TOOLBAR_ICON_TOP_INSET).abs() < 0.01,
                "icon not aligned with Library toolbar: {rect:?}"
            );
        }
        output.textures_delta.clear();
    }

    #[test]
    fn collapsed_sidebar_button_requests_toggle() {
        let ctx = Context::default();
        let icons = PdfIcons::new(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(1200.0, crate::theme::TITLEBAR_HEIGHT),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw.clone(), |ui| {
            let _ = toolbar(ui, &icons, "sample.pdf", false, WorkMode::Read, 104.0);
        });
        output.textures_delta.clear();
        let pos = Pos2::new(104.0 + TOOLBAR_ICON_SIZE * 0.5, 22.0);
        let mut click = raw;
        click.events.push(egui::Event::PointerMoved(pos));
        click.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        click.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        let mut output = ctx.run_ui(click, |ui| {
            let result = toolbar(ui, &icons, "sample.pdf", false, WorkMode::Read, 104.0);
            assert_eq!(result.action, Some(PdfToolbarAction::ToggleSidebar));
        });
        output.textures_delta.clear();
    }

    #[test]
    fn title_sits_close_to_home_button() {
        let ctx = Context::default();
        let icons = PdfIcons::new(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(1200.0, crate::theme::TITLEBAR_HEIGHT),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            let result = ui
                .scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(Rect::from_min_size(
                            Pos2::ZERO,
                            Vec2::new(1200.0, crate::theme::TITLEBAR_HEIGHT),
                        ))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        toolbar(ui, &icons, "sample 2.pdf", true, WorkMode::Read, 316.0 + 12.0)
                    },
                )
                .inner;
            // Title button starts 15pt after the Home icon (ending at 361.0)
            // and hugs the filename instead of filling the 240pt title box.
            let title_end = result.blank_rects[0].min.x;
            assert!(
                (440.0..500.0).contains(&title_end),
                "title button should hug filename, got end {title_end}"
            );
        });
        let title_text = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "sample 2.pdf" => {
                    Some(Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .expect("title text");
        let center_y = TOOLBAR_ICON_TOP_INSET + TOOLBAR_ICON_SIZE * 0.5;
        assert!(
            (title_text.center().y - center_y).abs() < 0.5,
            "title text should share the Home icon centre line: {title_text:?}"
        );
        output.textures_delta.clear();
    }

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
            result = Some(toolbar(
                ui,
                &icons,
                "sample.pdf",
                true,
                WorkMode::Read,
                104.0,
            ));
        });
        output.textures_delta.clear();
        let result = result.expect("toolbar ran");
        assert!(!result.blank_rects.is_empty());
        assert!(result.blank_rects.iter().any(|rect| rect.width() > 100.0));
    }
}
