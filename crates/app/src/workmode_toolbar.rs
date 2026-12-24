use egui::{Color32, Context, Pos2, Rect, Response, TextureHandle, Ui, Vec2};
use std::collections::HashMap;

use crate::pdf_toolbar::WorkMode;
use crate::icons::white_icon;
use crate::theme::TOOLBAR_ICON_SIZE;

const PILL_HEIGHT: f32 = 42.0;
const ICON_SIZE: f32 = TOOLBAR_ICON_SIZE;

macro_rules! svg {
    ($name:literal) => {
        include_bytes!(concat!("../../../assets/svg/", $name, ".svg"))
    };
}

const ICONS: [(&str, &[u8]); 37] = [
    ("cursor_arrow", svg!("cursor_arrow")),
    ("hand", svg!("hand")),
    ("highlight", svg!("markup_highlight")),
    ("strikeout", svg!("markup_strikeout")),
    ("underline", svg!("markup_underline")),
    ("squiggly", svg!("markup_squiggly")),
    ("note", svg!("markup_note")),
    ("pen", svg!("markup_pen")),
    ("highlighter", svg!("markup_highlighter")),
    ("rectangle", svg!("shape_rectangle")),
    ("circle", svg!("shape_circle")),
    ("line", svg!("shape_line")),
    ("arrow", svg!("shape_arrow")),
    ("eraser", svg!("markup_eraser")),
    ("emoji", svg!("markup_emoji")),
    ("color_wheel", svg!("color_wheel")),
    ("text", svg!("text")),
    ("image", svg!("image")),
    ("link", svg!("link")),
    ("fillsign_text", svg!("fillsign_text")),
    ("fillsign_date", svg!("fillsign_date")),
    ("fillsign_signature", svg!("fillsign_signature")),
    ("fillsign_check", svg!("fillsign_check")),
    ("fillsign_cross", svg!("fillsign_cross")),
    ("fillsign_stamp", svg!("fillsign_stamp")),
    ("pages_insert", svg!("pages_insert")),
    ("pages_append", svg!("pages_append")),
    ("pages_rotate", svg!("pages_rotate")),
    ("pages_copy", svg!("pages_copy")),
    ("pages_paste", svg!("pages_paste")),
    ("pages_extract", svg!("pages_extract")),
    ("pages_delete", svg!("pages_delete")),
    ("pages_exit", svg!("pages_exit")),
    ("tools_batch", svg!("tools_batch")),
    ("tools_merge", svg!("tools_merge")),
    ("tools_ocr", svg!("tools_ocr")),
    ("export", svg!("export")),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkupTool {
    Select,
    Hand,
    Highlight,
    Strikeout,
    Underline,
    Squiggly,
    Note,
    Pen,
    Highlighter,
    Rectangle,
    Circle,
    Line,
    Arrow,
    Eraser,
    Emoji,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTool {
    Select,
    Text,
    Image,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillSignTool {
    Selection,
    Hand,
    Text,
    Date,
    Signature,
    Check,
    Cross,
    Stamp,
    Image,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PagesTool {
    Insert,
    Append,
    Rotate,
    Copy,
    Paste,
    Extract,
    Delete,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolsTool {
    Batch,
    Combine,
    Ocr,
    Watermark,
    Export,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkToolbarAction {
    Markup(MarkupTool),
    Edit(EditTool),
    FillSign(FillSignTool),
    Pages(PagesTool),
    Tools(ToolsTool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WorkGroup {
    Selection,
    TextMarkup,
    Shape,
}

pub struct WorkToolbarState {
    markup: MarkupTool,
    edit: EditTool,
    fillsign: FillSignTool,
    pages: Option<PagesTool>,
    pages_clipboard: bool,
    pages_selected: usize,
    tools: Option<ToolsTool>,
    group_menu: Option<WorkGroup>,
    style_popover: bool,
    markup_color: (f32, f32, f32),
    markup_width: f32,
    icons: Option<IconSet>,
}

const MARKUP_COLORS: [(f32, f32, f32); 6] = [
    (0.98, 0.82, 0.25),
    (0.93, 0.26, 0.35),
    (0.25, 0.78, 0.72),
    (0.38, 0.55, 0.93),
    (0.55, 0.85, 0.35),
    (0.93, 0.55, 0.20),
];
const MARKUP_WIDTHS: [f32; 3] = [1.0, 2.0, 4.0];

impl WorkToolbarState {
    pub fn edit_tool(&self) -> EditTool {
        self.edit
    }

    pub fn markup_tool(&self) -> MarkupTool {
        self.markup
    }

    pub fn markup_color(&self) -> (f32, f32, f32) {
        self.markup_color
    }

    pub fn markup_width(&self) -> f32 {
        self.markup_width
    }

    pub fn fillsign_tool(&self) -> FillSignTool {
        self.fillsign
    }

    pub fn set_pages_clipboard(&mut self, available: bool) {
        self.pages_clipboard = available;
    }

    pub fn set_pages_selected(&mut self, count: usize) {
        self.pages_selected = count;
    }

    fn select_markup(&mut self, tool: MarkupTool) -> Option<WorkToolbarAction> {
        if self.markup == tool && Self::markup_has_style(tool) {
            self.style_popover = !self.style_popover;
            return None;
        }
        self.markup = tool;
        self.group_menu = None;
        self.style_popover = false;
        match tool {
            MarkupTool::Pen => {
                self.markup_color = (0.0, 0.0, 0.0);
                self.markup_width = 2.0;
            }
            MarkupTool::Highlighter => {
                self.markup_color = (1.0, 0.84, 0.0);
                self.markup_width = 20.0;
            }
            MarkupTool::Rectangle
            | MarkupTool::Circle
            | MarkupTool::Line
            | MarkupTool::Arrow => {
                self.markup_color = (0.9, 0.2, 0.2);
                self.markup_width = 2.0;
            }
            MarkupTool::Highlight | MarkupTool::Strikeout | MarkupTool::Underline
            | MarkupTool::Squiggly => {
                self.markup_color = MARKUP_COLORS[0];
                self.markup_width = 2.0;
            }
            _ => {}
        }
        Some(WorkToolbarAction::Markup(tool))
    }

    fn markup_has_style(tool: MarkupTool) -> bool {
        !matches!(
            tool,
            MarkupTool::Select | MarkupTool::Hand | MarkupTool::Eraser
        )
    }
}

impl Default for WorkToolbarState {
    fn default() -> Self {
        Self {
            markup: MarkupTool::Select,
            edit: EditTool::Select,
            fillsign: FillSignTool::Selection,
            pages: None,
            pages_clipboard: false,
            pages_selected: 0,
            tools: None,
            group_menu: None,
            style_popover: false,
            markup_color: (0.98, 0.82, 0.25),
            markup_width: 2.0,
            icons: None,
        }
    }
}

struct IconSet(HashMap<&'static str, TextureHandle>);

impl IconSet {
    fn new(ctx: &Context) -> Self {
        let mut textures: HashMap<&'static str, TextureHandle> = HashMap::new();
        for (name, bytes) in ICONS {
            if let Some(texture) = white_icon(ctx, bytes, name, TOOLBAR_ICON_SIZE) {
                textures.insert(name, texture);
            }
        }
        Self(textures)
    }
}

const BUTTON_WASH: f32 = 30.0;
fn hover_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(170, 170, 170, 51)
}

const GROUP_MAIN_W: f32 = 34.0;
const GROUP_ARROW_W: f32 = 10.0;
const GROUP_H: f32 = 44.0;
const GROUP_WASH: f32 = 28.0;

fn group_button(
    ui: &mut Ui,
    icons: &IconSet,
    id: &str,
    icon_name: &str,
    hover: &str,
    selected: bool,
    menu_open: bool,
) -> (Response, Response) {
    let center_y = ui.max_rect().center().y;
    let main_rect = Rect::from_min_size(
        Pos2::new(ui.cursor().min.x, center_y - GROUP_H * 0.5),
        Vec2::new(GROUP_MAIN_W, GROUP_H),
    );
    let arrow_rect = Rect::from_min_size(
        Pos2::new(main_rect.max.x, main_rect.min.y),
        Vec2::new(GROUP_ARROW_W, GROUP_H),
    );
    let main = ui.interact(
        main_rect,
        ui.make_persistent_id(("work-group", id, "main")),
        egui::Sense::click(),
    );
    let arrow = ui.interact(
        arrow_rect,
        ui.make_persistent_id(("work-group", id, "arrow")),
        egui::Sense::click(),
    );
    let wash = Rect::from_center_size(main_rect.center(), Vec2::splat(GROUP_WASH));
    if selected || main.hovered() || menu_open {
        ui.painter().rect_filled(wash, 6.0, hover_bg());
    }
    if let Some(texture) = icons.0.get(icon_name) {
        let color = if ui.visuals().dark_mode {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        ui.painter().image(
            texture.id(),
            Rect::from_center_size(main_rect.center(), Vec2::splat(ICON_SIZE)),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            color,
        );
    }
    let arrow_center = Pos2::new(arrow_rect.center().x, main_rect.center().y);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(arrow_center.x - 3.0, arrow_center.y - 1.5),
            Pos2::new(arrow_center.x + 3.0, arrow_center.y - 1.5),
            Pos2::new(arrow_center.x, arrow_center.y + 2.5),
        ],
        ui.visuals().text_color(),
        egui::Stroke::NONE,
    ));
    ui.advance_cursor_after_rect(Rect::from_min_size(
        main_rect.min,
        Vec2::new(GROUP_MAIN_W + GROUP_ARROW_W, GROUP_H),
    ));
    (main.on_hover_text(hover), arrow.on_hover_text(format!("{hover} options")))
}

fn icon_button(
    ui: &mut Ui,
    icons: &IconSet,
    name: &str,
    hover: &str,
    selected: bool,
    enabled: bool,
) -> Response {
    let button_rect = Rect::from_min_size(
        Pos2::new(ui.cursor().min.x, ui.max_rect().center().y - PILL_HEIGHT * 0.5),
        Vec2::new(PILL_HEIGHT, PILL_HEIGHT),
    );
    let response = ui.interact(
        button_rect,
        ui.make_persistent_id(("work-tool", name)),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let wash = Rect::from_center_size(button_rect.center(), Vec2::splat(BUTTON_WASH));
    if selected || response.hovered() {
        ui.painter().rect_filled(wash, 6.0, hover_bg());
    }
    if let Some(texture) = icons.0.get(name) {
        let icon_color = if ui.visuals().dark_mode {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        ui.painter().image(
            texture.id(),
            Rect::from_center_size(button_rect.center(), Vec2::splat(ICON_SIZE)),
            Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
            icon_color,
        );
    } else {
        ui.painter().text(
            button_rect.center(),
            egui::Align2::CENTER_CENTER,
            hover,
            egui::FontId::proportional(12.0),
            ui.visuals().text_color(),
        );
    }
    ui.advance_cursor_after_rect(button_rect);
    response.on_hover_text(hover)
}

pub fn ui(
    ui: &mut Ui,
    rect: Rect,
    mode: WorkMode,
    state: &mut WorkToolbarState,
) -> Option<WorkToolbarAction> {
    let ctx = ui.ctx().clone();
    let icons = state.icons.take().unwrap_or_else(|| IconSet::new(&ctx));
    if mode == WorkMode::Pages {
        let action = pages_toolbar_ui(ui, &icons, state);
        state.icons = Some(icons);
        return action;
    }
    let mut action = None;

    // ThemeColor.tertiaryColor: 0xEFEFEF (light) / 0x323232 (dark).
    let pill_bg = if ui.visuals().dark_mode {
        Color32::from_rgb(0x32, 0x32, 0x32)
    } else {
        Color32::from_rgb(0xEF, 0xEF, 0xEF)
    };
    // Old GPUI sizes the pill to its content and centres it in the overlay.
    let content_width = match mode {
        WorkMode::Markup => 44.0 * 3.0 + 42.0 * 5.0,
        WorkMode::Edit => 42.0 * 4.0,
        WorkMode::FillSign => 42.0 * 9.0,
        WorkMode::Pages => 42.0 * 8.0,
        WorkMode::Tools => 42.0 * 5.0,
        WorkMode::Read => 0.0,
    };
    let pill_rect = if content_width > 0.0 {
        Rect::from_center_size(
            rect.center(),
            Vec2::new(content_width + 8.0, rect.height()),
        )
    } else {
        rect
    };
    ui.painter().rect_filled(pill_rect, 10.0, pill_bg);
    let inner_rect = pill_rect.shrink2(Vec2::new(4.0, 0.0));
    let result = ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            // Buttons are 42pt-wide tiles laid edge to edge; egui's default
            // item spacing would widen the row past the pill and clip the
            // rightmost button.
            ui.spacing_mut().item_spacing.x = 0.0;
            match mode {
            WorkMode::Markup => {
                action = markup_ui(ui, &icons, state);
            }
            WorkMode::Edit => {
                action = edit_ui(ui, &icons, state);
            }
            WorkMode::FillSign => {
                action = fillsign_ui(ui, &icons, state);
            }
            WorkMode::Pages => {
                action = pages_ui(ui, &icons, state);
            }
            WorkMode::Tools => {
                action = tools_ui(ui, &icons, state);
            }
            WorkMode::Read => {}
            }
        },
    );
    let _ = result;
    if mode == WorkMode::Markup {
        if let Some(menu_action) = draw_group_menu(ui, &icons, state, rect) {
            action = Some(menu_action);
        }
        draw_style_popover(ui, state, rect, pill_rect);
    }
    state.icons = Some(icons);
    action
}

fn markup_ui(
    ui: &mut Ui,
    icons: &IconSet,
    state: &mut WorkToolbarState,
) -> Option<WorkToolbarAction> {
    let mut action = None;
    let selection = [
        ("cursor_arrow", "Selection Tool", MarkupTool::Select),
        ("hand", "Hand Tool", MarkupTool::Hand),
    ];
    let text = [
        ("highlight", "Highlight", MarkupTool::Highlight),
        ("strikeout", "Strikethrough", MarkupTool::Strikeout),
        ("underline", "Underline", MarkupTool::Underline),
        ("squiggly", "Squiggly", MarkupTool::Squiggly),
    ];
    let shape = [
        ("rectangle", "Rectangle", MarkupTool::Rectangle),
        ("circle", "Circle", MarkupTool::Circle),
        ("line", "Line", MarkupTool::Line),
        ("arrow", "Arrow", MarkupTool::Arrow),
    ];

    for (group, items) in [
        (WorkGroup::Selection, &selection[..]),
        (WorkGroup::TextMarkup, &text[..]),
        (WorkGroup::Shape, &shape[..]),
    ] {
        let current = items
            .iter()
            .find(|(_, _, tool)| *tool == state.markup)
            .copied()
            .unwrap_or(items[0]);
        let (main, arrow) = group_button(
            ui,
            icons,
            match group {
                WorkGroup::Selection => "selection",
                WorkGroup::TextMarkup => "text",
                WorkGroup::Shape => "shape",
            },
            current.0,
            current.1,
            items.iter().any(|(_, _, tool)| *tool == state.markup),
            state.group_menu == Some(group),
        );
        if main.clicked() {
            action = state.select_markup(current.2);
        }
        if arrow.clicked() {
            state.style_popover = false;
            state.group_menu = if state.group_menu == Some(group) {
                None
            } else {
                Some(group)
            };
        }
    }
    for (name, hover, tool) in [
        ("note", "Sticky Note", MarkupTool::Note),
        ("pen", "Pen", MarkupTool::Pen),
        ("highlighter", "Highlighter", MarkupTool::Highlighter),
        ("eraser", "Eraser", MarkupTool::Eraser),
        ("emoji", "Stickers", MarkupTool::Emoji),
    ] {
        if icon_button(ui, icons, name, hover, state.markup == tool, true).clicked() {
            action = state.select_markup(tool);
        }
    }

    action
}

fn draw_group_menu(
    ui: &mut Ui,
    icons: &IconSet,
    state: &mut WorkToolbarState,
    toolbar_rect: Rect,
) -> Option<WorkToolbarAction> {
    let group = state.group_menu?;
    let selection: &[(&str, &str, MarkupTool)] = &[
        ("cursor_arrow", "Selection Tool", MarkupTool::Select),
        ("hand", "Hand Tool", MarkupTool::Hand),
    ];
    let text: &[(&str, &str, MarkupTool)] = &[
        ("highlight", "Highlight", MarkupTool::Highlight),
        ("strikeout", "Strikethrough", MarkupTool::Strikeout),
        ("underline", "Underline", MarkupTool::Underline),
        ("squiggly", "Squiggly", MarkupTool::Squiggly),
    ];
    let shape: &[(&str, &str, MarkupTool)] = &[
        ("rectangle", "Rectangle", MarkupTool::Rectangle),
        ("circle", "Circle", MarkupTool::Circle),
        ("line", "Line", MarkupTool::Line),
        ("arrow", "Arrow", MarkupTool::Arrow),
    ];
    let items = match group {
        WorkGroup::Selection => selection,
        WorkGroup::TextMarkup => text,
        WorkGroup::Shape => shape,
    };
    let menu = Rect::from_min_size(
        Pos2::new(toolbar_rect.center().x - 80.0, toolbar_rect.max.y + 2.0),
        Vec2::new(160.0, items.len() as f32 * 26.0 + 8.0),
    );
    ui.painter().rect_filled(
        menu,
        6.0,
        if ui.visuals().dark_mode {
            Color32::from_rgb(0x2C, 0x2C, 0x2E)
        } else {
            Color32::WHITE
        },
    );
    let mut action = None;
    for (index, (name, hover, tool)) in items.iter().enumerate() {
        let item = Rect::from_min_size(
            Pos2::new(menu.min.x + 4.0, menu.min.y + 4.0 + index as f32 * 26.0),
            Vec2::new(menu.width() - 8.0, 26.0),
        );
        let response = ui.interact(
            item,
            ui.make_persistent_id(("work-group-menu", group, *tool)),
            egui::Sense::click(),
        );
        if response.hovered() {
            ui.painter().rect_filled(item, 4.0, hover_bg());
        }
        if let Some(texture) = icons.0.get(*name) {
            ui.painter().image(
                texture.id(),
                Rect::from_center_size(
                    Pos2::new(item.min.x + 16.0, item.center().y),
                    Vec2::splat(16.0),
                ),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                if ui.visuals().dark_mode {
                    Color32::WHITE
                } else {
                    Color32::BLACK
                },
            );
        }
        ui.painter().text(
            Pos2::new(item.min.x + 32.0, item.center().y),
            egui::Align2::LEFT_CENTER,
            *hover,
            egui::FontId::proportional(12.0),
            ui.visuals().text_color(),
        );
        if response.clicked() {
            action = state.select_markup(*tool);
        }
    }
    action
}

fn draw_style_popover(
    ui: &mut Ui,
    state: &mut WorkToolbarState,
    rect: Rect,
    pill_rect: Rect,
) {
    if !state.style_popover {
        return;
    }
    let popover = Rect::from_min_size(
        Pos2::new(rect.center().x - 110.0, pill_rect.max.y + 4.0),
        Vec2::new(220.0, 78.0),
    );
    let pointer = ui.input(|input| input.pointer.latest_pos());
    if ui.input(|input| input.pointer.primary_clicked())
        && pointer.is_some_and(|pos| !popover.contains(pos) && !pill_rect.contains(pos))
    {
        state.style_popover = false;
        return;
    }
    ui.painter().rect_filled(
        popover,
        8.0,
        if ui.visuals().dark_mode {
            Color32::from_rgb(0x2C, 0x2C, 0x2E)
        } else {
            Color32::WHITE
        },
    );
    ui.painter().rect_stroke(
        popover,
        8.0,
        egui::Stroke::new(1.0, Color32::from_black_alpha(30)),
        egui::StrokeKind::Inside,
    );
    for (index, color) in MARKUP_COLORS.iter().enumerate() {
        let swatch = Rect::from_center_size(
            Pos2::new(popover.min.x + 22.0 + index as f32 * 35.0, popover.min.y + 24.0),
            Vec2::splat(22.0),
        );
        let rgb = Color32::from_rgb(
            (color.0 * 255.0) as u8,
            (color.1 * 255.0) as u8,
            (color.2 * 255.0) as u8,
        );
        let response = ui.interact(
            swatch,
            ui.make_persistent_id(("markup-color", index)),
            egui::Sense::click(),
        );
        ui.painter().circle_filled(swatch.center(), 10.0, rgb);
        if *color == state.markup_color {
            ui.painter().circle_stroke(
                swatch.center(),
                12.0,
                egui::Stroke::new(2.0, ui.visuals().text_color()),
            );
        }
        if response.clicked() {
            state.markup_color = *color;
        }
    }
    for (index, width) in MARKUP_WIDTHS.iter().enumerate() {
        let item = Rect::from_min_size(
            Pos2::new(popover.min.x + 12.0 + index as f32 * 66.0, popover.min.y + 42.0),
            Vec2::new(60.0, 28.0),
        );
        let response = ui.interact(
            item,
            ui.make_persistent_id(("markup-width", index)),
            egui::Sense::click(),
        );
        if response.hovered() || *width == state.markup_width {
            ui.painter().rect_filled(item, 5.0, hover_bg());
        }
        let line_color = Color32::from_rgb(
            (state.markup_color.0 * 255.0) as u8,
            (state.markup_color.1 * 255.0) as u8,
            (state.markup_color.2 * 255.0) as u8,
        );
        let y = item.center().y;
        ui.painter().line_segment(
            [
                Pos2::new(item.min.x + 10.0, y),
                Pos2::new(item.max.x - 10.0, y),
            ],
            egui::Stroke::new((*width * 1.5).max(1.0), line_color),
        );
        if response.clicked() {
            state.markup_width = *width;
        }
    }
}

fn edit_ui(ui: &mut Ui, icons: &IconSet, state: &mut WorkToolbarState) -> Option<WorkToolbarAction> {
    let mut action = None;
    let tools = [
        ("cursor_arrow", "Selection Tool", EditTool::Select),
        ("text", "Text", EditTool::Text),
        ("image", "Image", EditTool::Image),
        ("link", "Link", EditTool::Link),
    ];
    ui.horizontal(|ui| {
        for (name, hover, tool) in tools {
            if icon_button(ui, icons, name, hover, state.edit == tool, true).clicked() {
                state.edit = tool;
                action = Some(WorkToolbarAction::Edit(tool));
            }
        }
    });
    action
}

fn fillsign_ui(ui: &mut Ui, icons: &IconSet, state: &mut WorkToolbarState) -> Option<WorkToolbarAction> {
    let mut action = None;
    let tools = [
        ("cursor_arrow", "Selection Tool", FillSignTool::Selection),
        ("hand", "Hand Tool", FillSignTool::Hand),
        ("fillsign_text", "Text", FillSignTool::Text),
        ("fillsign_date", "Date", FillSignTool::Date),
        ("fillsign_signature", "Signature", FillSignTool::Signature),
        ("fillsign_check", "Check", FillSignTool::Check),
        ("fillsign_cross", "Cross", FillSignTool::Cross),
        ("fillsign_stamp", "Stamp", FillSignTool::Stamp),
        ("image", "Image", FillSignTool::Image),
    ];
    ui.horizontal(|ui| {
        for (name, hover, tool) in tools {
            if icon_button(ui, icons, name, hover, state.fillsign == tool, true).clicked() {
                state.fillsign = tool;
                action = Some(WorkToolbarAction::FillSign(tool));
            }
        }
    });
    action
}

fn pages_toolbar_ui(
    ui: &mut Ui,
    icons: &IconSet,
    state: &mut WorkToolbarState,
) -> Option<WorkToolbarAction> {
    const PILL_H: f32 = 42.0;
    const WASH_H: f32 = 26.0;
    const GAP: f32 = 8.0;
    const INSET: f32 = 8.0;
    const ICON: f32 = 22.0;
    const FONT: f32 = 13.0;
    let dark = ui.visuals().dark_mode;
    let pill_bg = if dark {
        Color32::from_rgb(0x32, 0x32, 0x32)
    } else {
        Color32::from_rgb(0xEF, 0xEF, 0xEF)
    };
    let fg = if dark { Color32::WHITE } else { Color32::BLACK };
    let muted = if dark {
        Color32::from_rgb(0x98, 0x98, 0x9D)
    } else {
        Color32::from_rgb(0x8E, 0x8E, 0x93)
    };
    let hover_bg = if dark {
        Color32::from_white_alpha(51)
    } else {
        Color32::from_black_alpha(51)
    };
    let has_selection = state.pages_selected > 0;
    let items: [(&str, &str, PagesTool, bool); 8] = [
        ("pages_insert", "Insert Page", PagesTool::Insert, true),
        ("pages_append", "Append File", PagesTool::Append, true),
        ("pages_rotate", "Rotate", PagesTool::Rotate, has_selection),
        ("pages_copy", "Copy", PagesTool::Copy, has_selection),
        ("pages_paste", "Paste", PagesTool::Paste, state.pages_clipboard),
        ("pages_extract", "Extract", PagesTool::Extract, has_selection),
        ("pages_delete", "Delete", PagesTool::Delete, has_selection),
        ("pages_exit", "Exit", PagesTool::Exit, true),
    ];
    let widths: Vec<f32> = items
        .iter()
        .map(|(_, title, ..)| {
            let text_width: f32 = title
                .chars()
                .map(|ch| if ch.is_ascii() { 7.0 } else { 13.0 })
                .sum();
            49.0 + text_width
        })
        .collect();
    let total_width = widths.iter().sum::<f32>()
        + GAP * (items.len() - 1) as f32
        + INSET * 2.0;
    let pill_rect = Rect::from_center_size(
        Pos2::new(
            ui.max_rect().center().x,
            ui.max_rect().min.y + 10.0 + PILL_H * 0.5,
        ),
        Vec2::new(total_width, PILL_H),
    );
    ui.painter().rect_filled(pill_rect, 10.0, pill_bg);
    let mut cursor_x = pill_rect.min.x + INSET;
    let mut action = None;
    for ((name, title, tool, enabled), width) in items.into_iter().zip(widths) {
        let button_rect = Rect::from_min_size(
            Pos2::new(cursor_x, pill_rect.min.y),
            Vec2::new(width, PILL_H),
        );
        let response = ui.interact(
            button_rect,
            ui.make_persistent_id(("pages-toolbar", name)),
            if enabled {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        );
        let color = if enabled { fg } else { muted };
        if response.hovered() && enabled {
            let wash_rect = Rect::from_center_size(button_rect.center(), Vec2::new(width, WASH_H));
            ui.painter().rect_filled(wash_rect, 6.0, hover_bg);
        }
        if let Some(texture) = icons.0.get(name) {
            let icon_rect = Rect::from_min_size(
                Pos2::new(button_rect.min.x + 10.0, button_rect.center().y - ICON * 0.5),
                Vec2::splat(ICON),
            );
            ui.painter().image(
                texture.id(),
                icon_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                color,
            );
        }
        ui.painter().text(
            Pos2::new(
                button_rect.min.x + 10.0 + ICON + 5.0,
                button_rect.center().y,
            ),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(FONT),
            color,
        );
        if response.clicked() && enabled {
            state.pages = Some(tool);
            action = Some(WorkToolbarAction::Pages(tool));
        }
        cursor_x += width + GAP;
    }
    action
}

fn pages_ui(ui: &mut Ui, icons: &IconSet, state: &mut WorkToolbarState) -> Option<WorkToolbarAction> {
    let mut action = None;
    let tools = [
        ("pages_insert", "Insert Page", PagesTool::Insert, true),
        ("pages_append", "Append File", PagesTool::Append, true),
        ("pages_rotate", "Rotate Pages", PagesTool::Rotate, true),
        ("pages_copy", "Copy Pages", PagesTool::Copy, true),
        ("pages_paste", "Paste Pages", PagesTool::Paste, state.pages_clipboard),
        ("pages_extract", "Extract Pages", PagesTool::Extract, true),
        ("pages_delete", "Delete Pages", PagesTool::Delete, true),
        ("pages_exit", "Exit Pages", PagesTool::Exit, true),
    ];
    ui.horizontal(|ui| {
        for (name, hover, tool, enabled) in tools {
            if icon_button(ui, icons, name, hover, state.pages == Some(tool), enabled).clicked() {
                state.pages = Some(tool);
                action = Some(WorkToolbarAction::Pages(tool));
            }
        }
    });
    action
}

fn tools_ui(ui: &mut Ui, icons: &IconSet, state: &mut WorkToolbarState) -> Option<WorkToolbarAction> {
    let mut action = None;
    let tools = [
        ("tools_batch", "Batch Processing", ToolsTool::Batch),
        ("tools_merge", "Combine Files", ToolsTool::Combine),
        ("tools_ocr", "OCR", ToolsTool::Ocr),
        ("edit_watermark", "Watermark", ToolsTool::Watermark),
        ("export", "Export", ToolsTool::Export),
    ];
    ui.horizontal(|ui| {
        for (name, hover, tool) in tools {
            if icon_button(ui, icons, name, hover, state.tools == Some(tool), true).clicked() {
                state.tools = Some(tool);
                action = Some(WorkToolbarAction::Tools(tool));
            }
        }
    });
    action
}
