use egui::{Color32, Context, Pos2, Rect, Response, Shape, Stroke, TextureHandle, Ui, Vec2};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::icons::white_icon;
use crate::pdf_toolbar::WorkMode;
use crate::theme::TOOLBAR_ICON_SIZE;

const PILL_HEIGHT: f32 = 42.0;
const ICON_SIZE: f32 = TOOLBAR_ICON_SIZE;

// macOS `MarkupColorPopoverController` / GPUI `MarkupToolbar` geometry.
const POPOVER_WIDTH: f32 = 300.0;
const POPOVER_INSET: f32 = 16.0;
const POPOVER_TITLE_H: f32 = 18.0;
const TITLE_CONTENT_GAP: f32 = 14.0;
const SECTION_GAP: f32 = 8.0;
const POPOVER_SLIDER_H: f32 = 24.0;
const POPOVER_SWATCH_SIZE: f32 = 24.0;
const POPOVER_SWATCH_ROW_H: f32 = 38.0;
const POPOVER_ANIM_DURATION: Duration = Duration::from_millis(150);
const MARKUP_POPOVER_COLORS: [(f32, f32, f32); 6] = [
    (0.98, 0.82, 0.25),
    (0.93, 0.26, 0.35),
    (0.25, 0.78, 0.72),
    (0.38, 0.55, 0.93),
    (0.55, 0.85, 0.35),
    (0.93, 0.55, 0.20),
];
const SHAPE_STROKE_COLORS: [(f32, f32, f32); 5] = [
    (0.98, 0.27, 0.27),
    (0.07, 0.07, 0.07),
    (0.20, 0.60, 0.95),
    (0.18, 0.75, 0.45),
    (0.98, 0.75, 0.15),
];
const SHAPE_FILL_COLORS: [(f32, f32, f32); 5] = [
    (0.98, 0.75, 0.15),
    (0.98, 0.40, 0.35),
    (0.40, 0.75, 0.95),
    (0.45, 0.80, 0.55),
    (0.60, 0.55, 0.95),
];
const ACCENT_PINK: Color32 = Color32::from_rgb(0xF2, 0x4C, 0x90);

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

impl MarkupTool {
    fn group(self) -> Option<WorkGroup> {
        match self {
            Self::Select | Self::Hand => Some(WorkGroup::Selection),
            Self::Highlight | Self::Strikeout | Self::Underline | Self::Squiggly => {
                Some(WorkGroup::TextMarkup)
            }
            Self::Rectangle | Self::Circle | Self::Line | Self::Arrow => Some(WorkGroup::Shape),
            _ => None,
        }
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopoverKind {
    MarkupColor,
    Stroke,
    Shape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorRowAction {
    MarkupColor,
    StrokeColor,
    ShapeBorder,
    ShapeBorderClear,
    ShapeFill,
    ShapeFillClear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SliderKind {
    MarkupOpacity,
    StrokeOpacity,
    StrokeWidth,
    ShapeWidth,
}

pub struct WorkToolbarState {
    markup: MarkupTool,
    selection_tool: MarkupTool,
    text_tool: MarkupTool,
    shape_tool: MarkupTool,
    edit: EditTool,
    fillsign: FillSignTool,
    pages: Option<PagesTool>,
    pages_clipboard: bool,
    pages_selected: usize,
    tools: Option<ToolsTool>,
    group_menu: Option<WorkGroup>,
    group_menu_anchor: Option<Rect>,
    popover: Option<PopoverKind>,
    popover_anchor: Option<Rect>,
    popover_started: Option<Instant>,
    last_popover_button_down: Option<Instant>,
    markup_color: (f32, f32, f32),
    markup_opacity: f32,
    stroke_color: (f32, f32, f32),
    stroke_opacity: f32,
    stroke_width: f32,
    shape_color: (f32, f32, f32),
    shape_fill: Option<(f32, f32, f32)>,
    shape_width: f32,
    icons: Option<IconSet>,
}

impl WorkToolbarState {
    pub fn edit_tool(&self) -> EditTool {
        self.edit
    }

    pub fn markup_tool(&self) -> MarkupTool {
        self.markup
    }

    pub fn markup_color(&self) -> (f32, f32, f32) {
        match self.markup {
            MarkupTool::Pen | MarkupTool::Highlighter => self.stroke_color,
            MarkupTool::Rectangle
            | MarkupTool::Circle
            | MarkupTool::Line
            | MarkupTool::Arrow => self.shape_color,
            _ => self.markup_color,
        }
    }

    pub fn markup_width(&self) -> f32 {
        match self.markup {
            MarkupTool::Pen | MarkupTool::Highlighter => self.stroke_width,
            MarkupTool::Rectangle
            | MarkupTool::Circle
            | MarkupTool::Line
            | MarkupTool::Arrow => self.shape_width,
            _ => 2.0,
        }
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

    fn mark_popover_button_down(&mut self) {
        self.last_popover_button_down = Some(Instant::now());
    }

    fn is_toggle_button_down_out(&self) -> bool {
        self.last_popover_button_down
            .is_some_and(|t| t.elapsed() < Duration::from_millis(80))
    }

    fn hide_popover(&mut self) {
        self.popover = None;
        self.popover_anchor = None;
        self.popover_started = None;
    }

    fn show_popover(&mut self, kind: PopoverKind, anchor: Rect) {
        self.popover = Some(kind);
        self.popover_anchor = Some(anchor);
        self.popover_started = Some(Instant::now());
    }

    fn popover_reveal(&mut self) -> (f32, bool) {
        let Some(started) = self.popover_started else {
            return (1.0, false);
        };
        let elapsed = started.elapsed();
        if elapsed >= POPOVER_ANIM_DURATION {
            self.popover_started = None;
            return (1.0, false);
        }
        let t = elapsed.as_secs_f32() / POPOVER_ANIM_DURATION.as_secs_f32();
        (1.0 - (1.0 - t).powi(3), true)
    }

    fn select_markup(&mut self, tool: MarkupTool) -> Option<WorkToolbarAction> {
        self.markup = tool;
        match tool.group() {
            Some(WorkGroup::Selection) => self.selection_tool = tool,
            Some(WorkGroup::TextMarkup) => self.text_tool = tool,
            Some(WorkGroup::Shape) => self.shape_tool = tool,
            _ => {}
        }
        self.hide_popover();
        self.group_menu = None;
        Some(WorkToolbarAction::Markup(tool))
    }

    /// macOS `ToolButtonGroup.mainButtonClicked` → `selectButton` /
    /// `handleReclick`: first selection shows the property popover; reclicking
    /// the active tool toggles it.
    fn main_button_clicked(
        &mut self,
        group: WorkGroup,
        tool: MarkupTool,
        anchor: Rect,
    ) -> Option<WorkToolbarAction> {
        let kind = match group {
            WorkGroup::TextMarkup => Some(PopoverKind::MarkupColor),
            WorkGroup::Shape => Some(PopoverKind::Shape),
            WorkGroup::Selection => None,
        };
        let Some(kind) = kind else {
            return self.select_markup(tool);
        };
        let was_open = self.popover == Some(kind);
        let was_active = self.markup == tool;
        let action = self.select_markup(tool);
        let next = if was_active {
            if was_open { None } else { Some(kind) }
        } else {
            Some(kind)
        };
        match next {
            Some(k) => self.show_popover(k, anchor),
            None => self.hide_popover(),
        }
        action
    }

    fn stroke_button_clicked(
        &mut self,
        tool: MarkupTool,
        anchor: Rect,
    ) -> Option<WorkToolbarAction> {
        let was_open = self.popover == Some(PopoverKind::Stroke);
        let was_active = self.markup == tool;
        let action = self.select_markup(tool);
        let next = if was_active {
            if was_open {
                None
            } else {
                Some(PopoverKind::Stroke)
            }
        } else {
            Some(PopoverKind::Stroke)
        };
        match next {
            Some(k) => self.show_popover(k, anchor),
            None => self.hide_popover(),
        }
        action
    }

    fn toggle_menu(&mut self, group: WorkGroup, anchor: Rect) {
        self.hide_popover();
        self.group_menu = if self.group_menu == Some(group) {
            None
        } else {
            Some(group)
        };
        self.group_menu_anchor = Some(anchor);
    }

    fn apply_color_action(&mut self, action: ColorRowAction, color: Option<(f32, f32, f32)>) {
        match action {
            ColorRowAction::MarkupColor => self.markup_color = color.unwrap(),
            ColorRowAction::StrokeColor => self.stroke_color = color.unwrap(),
            ColorRowAction::ShapeBorder => self.shape_color = color.unwrap(),
            ColorRowAction::ShapeBorderClear => self.shape_color = (0.0, 0.0, 0.0),
            ColorRowAction::ShapeFill => self.shape_fill = color,
            ColorRowAction::ShapeFillClear => self.shape_fill = None,
        }
    }

    fn set_slider_value(&mut self, kind: SliderKind, value: f32) {
        match kind {
            SliderKind::MarkupOpacity => self.markup_opacity = value.clamp(0.0, 1.0),
            SliderKind::StrokeOpacity => self.stroke_opacity = value.clamp(0.0, 1.0),
            SliderKind::StrokeWidth => self.stroke_width = value.clamp(1.0, 30.0).round(),
            SliderKind::ShapeWidth => self.shape_width = value.clamp(1.0, 30.0).round(),
        }
    }
}

impl Default for WorkToolbarState {
    fn default() -> Self {
        Self {
            markup: MarkupTool::Select,
            selection_tool: MarkupTool::Select,
            text_tool: MarkupTool::Highlight,
            shape_tool: MarkupTool::Rectangle,
            edit: EditTool::Select,
            fillsign: FillSignTool::Selection,
            pages: None,
            pages_clipboard: false,
            pages_selected: 0,
            tools: None,
            group_menu: None,
            group_menu_anchor: None,
            popover: None,
            popover_anchor: None,
            popover_started: None,
            last_popover_button_down: None,
            markup_color: MARKUP_POPOVER_COLORS[0],
            markup_opacity: 1.0,
            stroke_color: (0.0, 0.0, 0.0),
            stroke_opacity: 1.0,
            stroke_width: 3.0,
            shape_color: (0.9, 0.2, 0.2),
            shape_fill: None,
            shape_width: 2.0,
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

/// Aligns an icon rect to the physical pixel grid so a 1:1 texture draw does
/// not land on a half-texel offset and blur thin SVG strokes.
fn snapped_icon_rect(ctx: &Context, center: Pos2, size: f32) -> Rect {
    let ppp = ctx.pixels_per_point().max(1.0);
    let min = Pos2::new(
        ((center.x - size * 0.5) * ppp).round() / ppp,
        ((center.y - size * 0.5) * ppp).round() / ppp,
    );
    Rect::from_min_size(min, Vec2::splat(size))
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
) -> (Response, Response, Rect) {
    let center_y = ui.max_rect().center().y;
    let group_rect = Rect::from_min_size(
        Pos2::new(ui.cursor().min.x, center_y - GROUP_H * 0.5),
        Vec2::new(GROUP_MAIN_W + GROUP_ARROW_W, GROUP_H),
    );
    let main_rect = Rect::from_min_size(
        group_rect.min,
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
            snapped_icon_rect(ui.ctx(), main_rect.center(), ICON_SIZE),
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
    ui.advance_cursor_after_rect(group_rect);
    (
        main.on_hover_text(hover),
        arrow.on_hover_text(format!("{hover} options")),
        group_rect,
    )
}

fn icon_button(
    ui: &mut Ui,
    icons: &IconSet,
    name: &str,
    hover: &str,
    selected: bool,
    enabled: bool,
) -> Response {
    markup_icon_button(ui, icons, name, hover, selected, enabled).0
}

fn markup_icon_button(
    ui: &mut Ui,
    icons: &IconSet,
    name: &str,
    hover: &str,
    selected: bool,
    enabled: bool,
) -> (Response, Rect) {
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
            snapped_icon_rect(ui.ctx(), button_rect.center(), ICON_SIZE),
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
    (response.on_hover_text(hover), button_rect)
}

pub fn ui(
    ui: &mut Ui,
    rect: Rect,
    mode: WorkMode,
    state: &mut WorkToolbarState,
    blur_source: Option<(egui::TextureId, Rect)>,
    target_format: crate::paint::TextureFormat,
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
        if let Some(menu_action) = draw_group_menu(ui, &icons, state, pill_rect) {
            action = Some(menu_action);
        }
        draw_property_popover(ui, state, pill_rect, blur_source, target_format);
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
        let (main, arrow, group_rect) = group_button(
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
        if ui.input(|i| i.pointer.primary_pressed())
            && main.hovered()
            && group != WorkGroup::Selection
        {
            state.mark_popover_button_down();
        }
        if main.clicked() {
            action = state.main_button_clicked(group, current.2, group_rect);
        }
        if arrow.clicked() {
            state.toggle_menu(group, group_rect);
        }
    }
    for (name, hover, tool) in [
        ("note", "Sticky Note", MarkupTool::Note),
        ("pen", "Pen", MarkupTool::Pen),
        ("highlighter", "Highlighter", MarkupTool::Highlighter),
        ("eraser", "Eraser", MarkupTool::Eraser),
        ("emoji", "Stickers", MarkupTool::Emoji),
    ] {
        let (response, button_rect) =
            markup_icon_button(ui, icons, name, hover, state.markup == tool, true);
        if ui.input(|i| i.pointer.primary_pressed())
            && response.hovered()
            && matches!(tool, MarkupTool::Pen | MarkupTool::Highlighter | MarkupTool::Emoji)
        {
            state.mark_popover_button_down();
        }
        if response.clicked() {
            if matches!(tool, MarkupTool::Pen | MarkupTool::Highlighter) {
                action = state.stroke_button_clicked(tool, button_rect);
            } else if tool == MarkupTool::Emoji {
                state.hide_popover();
                state.group_menu = None;
                action = state.select_markup(tool);
            } else {
                action = state.select_markup(tool);
            }
        }
    }

    action
}

fn with_alpha(color: Color32, reveal: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(
        r,
        g,
        b,
        ((a as f32) * reveal.clamp(0.0, 1.0)).round() as u8,
    )
}

fn rgb_color(color: (f32, f32, f32)) -> Color32 {
    Color32::from_rgb(
        (color.0 * 255.0).round() as u8,
        (color.1 * 255.0).round() as u8,
        (color.2 * 255.0).round() as u8,
    )
}

fn near_color(a: (f32, f32, f32), b: (f32, f32, f32)) -> bool {
    (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05 && (a.2 - b.2).abs() < 0.08
}

fn paint_soft_shadow(ui: &mut Ui, rect: Rect, radius: f32, reveal: f32) {
    for (offset, blur, alpha) in [(6.0, 12.0, 7), (3.0, 8.0, 11), (1.0, 4.0, 14)] {
        let shadow = rect
            .expand(blur * 0.5)
            .translate(Vec2::new(0.0, offset * 0.35));
        ui.painter().rect_filled(
            shadow,
            radius + blur * 0.5,
            with_alpha(Color32::from_black_alpha(alpha), reveal),
        );
    }
}

fn paint_popover_arrow(ui: &mut Ui, center_x: f32, top: f32, dark: bool, reveal: f32) {
    let color = if dark {
        Color32::from_rgb(0x3A, 0x3A, 0x3C)
    } else {
        Color32::from_rgb(0xFA, 0xFA, 0xFA)
    };
    ui.painter().add(Shape::convex_polygon(
        vec![
            Pos2::new(center_x - 9.0, top + 6.0),
            Pos2::new(center_x, top),
            Pos2::new(center_x + 9.0, top + 6.0),
        ],
        with_alpha(color, reveal),
        Stroke::NONE,
    ));
}

#[derive(Clone, Copy)]
struct PopoverStyle {
    dark: bool,
    reveal: f32,
}

type ColorPick = (ColorRowAction, Option<(f32, f32, f32)>);

fn paint_title_row(
    ui: &mut Ui,
    x: f32,
    y: f32,
    width: f32,
    title: &str,
    value: Option<String>,
    style: PopoverStyle,
) {
    let dark = style.dark;
    let reveal = style.reveal;
    let label = if dark {
        Color32::from_rgb(0x99, 0x99, 0x99)
    } else {
        Color32::from_rgb(0x8E, 0x8E, 0x93)
    };
    let value_color = if dark { Color32::WHITE } else { Color32::BLACK };
    let row = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, POPOVER_TITLE_H));
    ui.painter().text(
        row.left_center(),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(12.0),
        with_alpha(label, reveal),
    );
    if let Some(value) = value {
        ui.painter().text(
            row.right_center(),
            egui::Align2::RIGHT_CENTER,
            value,
            egui::FontId::proportional(13.0),
            with_alpha(value_color, reveal),
        );
    }
}

/// macOS NSSlider equivalent: 6pt round track, pink fill, white knob.
fn paint_slider(ui: &mut Ui, id: egui::Id, rect: Rect, fraction: f32, reveal: f32) -> Option<f32> {
    let knob_r = 6.0;
    let track_left = rect.min.x + knob_r;
    let track_right = rect.max.x - knob_r;
    let track_y = rect.center().y;
    let knob_x = track_left + (track_right - track_left).max(1.0) * fraction.clamp(0.0, 1.0);
    ui.painter().line_segment(
        [
            Pos2::new(track_left, track_y),
            Pos2::new(track_right, track_y),
        ],
        Stroke::new(6.0, with_alpha(Color32::from_black_alpha(64), reveal)),
    );
    if knob_x > track_left + 0.5 {
        ui.painter().line_segment(
            [Pos2::new(track_left, track_y), Pos2::new(knob_x, track_y)],
            Stroke::new(6.0, with_alpha(ACCENT_PINK, reveal)),
        );
    }
    ui.painter().circle_filled(
        Pos2::new(knob_x, track_y),
        9.0,
        with_alpha(Color32::from_black_alpha(38), reveal),
    );
    ui.painter().circle_filled(
        Pos2::new(knob_x, track_y),
        8.0,
        with_alpha(Color32::WHITE, reveal),
    );

    let response = ui.interact(rect, id, egui::Sense::click_and_drag());
    if response.clicked() || response.dragged() {
        let pointer = ui.input(|i| i.pointer.latest_pos())?;
        return Some(
            ((pointer.x - track_left) / (track_right - track_left).max(1.0)).clamp(0.0, 1.0),
        );
    }
    None
}

fn paint_rainbow_swatch(ui: &mut Ui, center: Pos2, reveal: f32) {
    const COLORS: [Color32; 6] = [
        Color32::from_rgb(0xFA, 0xF2, 0x4A),
        Color32::from_rgb(0xFF, 0x8A, 0x2E),
        Color32::from_rgb(0xFF, 0x3B, 0x91),
        Color32::from_rgb(0x70, 0x78, 0xFF),
        Color32::from_rgb(0x4A, 0xC9, 0xFF),
        Color32::from_rgb(0xB0, 0xFF, 0x99),
    ];
    let r = POPOVER_SWATCH_SIZE * 0.5 - 1.0;
    let seg = std::f32::consts::TAU / COLORS.len() as f32;
    for (index, color) in COLORS.iter().enumerate() {
        let start = index as f32 * seg;
        let end = start + seg + 0.06;
        let mut points = vec![center];
        let mut angle = start;
        while angle < end {
            points.push(Pos2::new(
                center.x + r * angle.cos(),
                center.y + r * angle.sin(),
            ));
            angle += seg / 5.0;
        }
        ui.painter().add(Shape::convex_polygon(
            points,
            with_alpha(*color, reveal),
            Stroke::NONE,
        ));
    }
    ui.painter().line_segment(
        [
            Pos2::new(center.x - 3.5, center.y - 1.0),
            Pos2::new(center.x, center.y + 2.5),
        ],
        Stroke::new(1.5, with_alpha(Color32::from_white_alpha(204), reveal)),
    );
    ui.painter().line_segment(
        [
            Pos2::new(center.x, center.y + 2.5),
            Pos2::new(center.x + 3.5, center.y - 1.0),
        ],
        Stroke::new(1.5, with_alpha(Color32::from_white_alpha(204), reveal)),
    );
}

fn paint_color_row(
    ui: &mut Ui,
    prefix: &str,
    row: Rect,
    colors: &[(f32, f32, f32)],
    selected: Option<(f32, f32, f32)>,
    show_clear: bool,
    style: PopoverStyle,
) -> Option<ColorPick> {
    let reveal = style.reveal;
    let x = row.min.x;
    let y = row.min.y;
    let width = row.width();
    let cells = colors.len() + usize::from(show_clear) + 1;
    let cell_w = (width + 16.0) / cells as f32;
    let row_left = x - 8.0;
    let center_y = y + POPOVER_SWATCH_ROW_H * 0.5;
    for index in 0..cells {
        let cell_x = row_left + index as f32 * cell_w;
        let center = Pos2::new(cell_x + cell_w * 0.5, center_y);
        if show_clear && index == 0 {
            let rect = Rect::from_center_size(center, Vec2::splat(POPOVER_SWATCH_SIZE));
            let response = ui.interact(
                rect,
                ui.make_persistent_id((prefix, "clear")),
                egui::Sense::click(),
            );
            ui.painter().circle_filled(
                center,
                POPOVER_SWATCH_SIZE * 0.5,
                with_alpha(Color32::WHITE, reveal),
            );
            ui.painter().circle_stroke(
                center,
                POPOVER_SWATCH_SIZE * 0.5,
                Stroke::new(1.0, with_alpha(Color32::from_black_alpha(51), reveal)),
            );
            if response.clicked() {
                return Some((
                    if prefix == "shape-fill" {
                        ColorRowAction::ShapeFillClear
                    } else {
                        ColorRowAction::ShapeBorderClear
                    },
                    None,
                ));
            }
            continue;
        }
        let color_index = index - usize::from(show_clear);
        if color_index < colors.len() {
            let color = colors[color_index];
            let is_selected = selected.is_some_and(|c| near_color(c, color));
            let rect = Rect::from_center_size(center, Vec2::splat(POPOVER_SWATCH_SIZE + 6.0));
            let response = ui.interact(
                rect,
                ui.make_persistent_id((prefix, color_index)),
                egui::Sense::click(),
            );
            if is_selected {
                ui.painter().circle_filled(
                    center,
                    POPOVER_SWATCH_SIZE * 0.5 + 3.0,
                    with_alpha(Color32::from_black_alpha(38), reveal),
                );
            }
            ui.painter().circle_filled(
                center,
                POPOVER_SWATCH_SIZE * 0.5,
                with_alpha(rgb_color(color), reveal),
            );
            if response.clicked() {
                return Some((
                    match prefix {
                        "markup-pop" => ColorRowAction::MarkupColor,
                        "stroke-pop" => ColorRowAction::StrokeColor,
                        "shape-border" => ColorRowAction::ShapeBorder,
                        _ => ColorRowAction::ShapeFill,
                    },
                    Some(color),
                ));
            }
        } else {
            paint_rainbow_swatch(ui, center, reveal);
        }
    }
    None
}

fn draw_group_menu(
    ui: &mut Ui,
    icons: &IconSet,
    state: &mut WorkToolbarState,
    pill_rect: Rect,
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
    let anchor = state.group_menu_anchor.unwrap_or(pill_rect);
    let menu = Rect::from_min_size(
        Pos2::new(anchor.min.x, pill_rect.max.y + 2.0),
        Vec2::new(160.0, items.len() as f32 * 26.0 + 8.0),
    );
    let pointer = ui.input(|i| i.pointer.latest_pos());
    if ui.input(|i| i.pointer.primary_pressed())
        && pointer.is_some_and(|pos| !menu.contains(pos) && !anchor.contains(pos))
        && !state.is_toggle_button_down_out()
    {
        state.group_menu = None;
        return None;
    }
    let dark = ui.visuals().dark_mode;
    paint_soft_shadow(ui, menu, 6.0, 1.0);
    ui.painter().rect_filled(
        menu,
        6.0,
        if dark {
            Color32::from_rgb(0x2C, 0x2C, 0x2E)
        } else {
            Color32::WHITE
        },
    );
    ui.painter().rect_stroke(
        menu,
        6.0,
        Stroke::new(
            1.0,
            if dark {
                Color32::from_rgb(0x3B, 0x3B, 0x3D)
            } else {
                Color32::from_rgb(0xD6, 0xD6, 0xD8)
            },
        ),
        egui::StrokeKind::Inside,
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
            ui.painter()
                .rect_filled(item, 4.0, Color32::from_black_alpha(15));
        }
        if let Some(texture) = icons.0.get(*name) {
            ui.painter().image(
                texture.id(),
                snapped_icon_rect(
                    ui.ctx(),
                    Pos2::new(item.min.x + 16.0, item.center().y),
                    16.0,
                ),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                if dark { Color32::WHITE } else { Color32::BLACK },
            );
        }
        ui.painter().text(
            Pos2::new(item.min.x + 32.0, item.center().y),
            egui::Align2::LEFT_CENTER,
            *hover,
            egui::FontId::proportional(12.0),
            ui.visuals().text_color(),
        );
        if state.markup == *tool {
            ui.painter().text(
                Pos2::new(item.max.x - 8.0, item.center().y),
                egui::Align2::RIGHT_CENTER,
                "✓",
                egui::FontId::proportional(12.0),
                ui.visuals().text_color(),
            );
        }
        if response.clicked() {
            action = state.select_markup(*tool);
        }
    }
    action
}

fn draw_property_popover(
    ui: &mut Ui,
    state: &mut WorkToolbarState,
    pill_rect: Rect,
    blur_source: Option<(egui::TextureId, Rect)>,
    target_format: crate::paint::TextureFormat,
) {
    let Some(kind) = state.popover else {
        return;
    };
    let (reveal, animating) = state.popover_reveal();
    if animating {
        ui.ctx().request_repaint();
    }
    let height = match kind {
        PopoverKind::MarkupColor => 158.0,
        PopoverKind::Stroke => 280.0,
        PopoverKind::Shape => 236.0,
    };
    let anchor = state.popover_anchor.unwrap_or(pill_rect);
    let popover = Rect::from_min_size(
        Pos2::new(
            anchor.min.x + (GROUP_MAIN_W - POPOVER_WIDTH) * 0.5,
            pill_rect.max.y + 4.0 + (1.0 - reveal) * -6.0,
        ),
        Vec2::new(POPOVER_WIDTH, height),
    );
    let pointer = ui.input(|i| i.pointer.latest_pos());
    if ui.input(|i| i.pointer.primary_pressed())
        && pointer.is_some_and(|pos| !popover.contains(pos) && !pill_rect.contains(pos))
        && !state.is_toggle_button_down_out()
    {
        state.hide_popover();
        return;
    }
    let dark = ui.visuals().dark_mode;
    let style = PopoverStyle { dark, reveal };
    let separator = if dark {
        Color32::from_white_alpha(51)
    } else {
        Color32::from_black_alpha(26)
    };
    let bg = if dark {
        Color32::from_rgba_unmultiplied(58, 58, 60, 194)
    } else {
        Color32::from_rgba_unmultiplied(250, 250, 250, 184)
    };
    paint_soft_shadow(ui, popover, 12.0, reveal);
    if let Some((_, source_rect)) = blur_source {
        crate::paint::paint_backdrop_blur(
            ui,
            popover,
            source_rect,
            12.0,
            with_alpha(bg, reveal),
            reveal,
            target_format,
        );
    } else {
        ui.painter()
            .rect_filled(popover, 12.0, with_alpha(bg, reveal));
    }
    paint_popover_arrow(ui, popover.center().x, popover.min.y - 6.0, dark, reveal);
    ui.painter().rect_stroke(
        popover,
        12.0,
        Stroke::new(1.0, with_alpha(separator, reveal)),
        egui::StrokeKind::Inside,
    );

    let x = popover.min.x + POPOVER_INSET;
    let content_w = POPOVER_WIDTH - 2.0 * POPOVER_INSET;
    let mut y = popover.min.y + 12.0;

    match kind {
        PopoverKind::MarkupColor => {
            paint_title_row(
                ui,
                x,
                y,
                content_w,
                "Opacity",
                Some(format!(
                    "{}%",
                    (state.markup_opacity * 100.0).round() as i32
                )),
                style,
            );
            y += POPOVER_TITLE_H + TITLE_CONTENT_GAP;
            let slider =
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, POPOVER_SLIDER_H));
            if let Some(v) = paint_slider(
                ui,
                ui.make_persistent_id("popover-markup-opacity"),
                slider,
                state.markup_opacity,
                reveal,
            ) {
                state.set_slider_value(SliderKind::MarkupOpacity, v);
            }
            y += POPOVER_SLIDER_H + SECTION_GAP;
            paint_title_row(ui, x, y, content_w, "Color", None, style);
            y += POPOVER_TITLE_H + TITLE_CONTENT_GAP;
            if let Some((action, color)) = paint_color_row(
                ui,
                "markup-pop",
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, POPOVER_SWATCH_ROW_H)),
                &MARKUP_POPOVER_COLORS,
                Some(state.markup_color),
                false,
                style,
            ) {
                state.apply_color_action(action, color);
            }
        }
        PopoverKind::Stroke => {
            let wave = Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, 50.0));
            let mut points = Vec::new();
            let mut px = wave.min.x + 16.0;
            while px <= wave.max.x - 16.0 {
                let py = wave.center().y
                    + 4.0 * ((px - wave.min.x - 16.0) / 16.0 * std::f32::consts::PI).sin();
                points.push(Pos2::new(px, py));
                px += 2.0;
            }
            ui.painter().add(Shape::line(
                points,
                Stroke::new(3.0, with_alpha(rgb_color(state.stroke_color), reveal)),
            ));
            y += 50.0 + SECTION_GAP;
            paint_title_row(
                ui,
                x,
                y,
                content_w,
                "Line Width",
                Some(format!("{} pt", state.stroke_width.round() as i32)),
                style,
            );
            y += POPOVER_TITLE_H + TITLE_CONTENT_GAP;
            let slider =
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, POPOVER_SLIDER_H));
            if let Some(v) = paint_slider(
                ui,
                ui.make_persistent_id("popover-stroke-width"),
                slider,
                (state.stroke_width - 1.0) / 29.0,
                reveal,
            ) {
                state.set_slider_value(SliderKind::StrokeWidth, 1.0 + v * 29.0);
            }
            y += POPOVER_SLIDER_H + SECTION_GAP;
            paint_title_row(
                ui,
                x,
                y,
                content_w,
                "Opacity",
                Some(format!(
                    "{}%",
                    (state.stroke_opacity * 100.0).round() as i32
                )),
                style,
            );
            y += POPOVER_TITLE_H + TITLE_CONTENT_GAP;
            let slider =
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, POPOVER_SLIDER_H));
            if let Some(v) = paint_slider(
                ui,
                ui.make_persistent_id("popover-stroke-opacity"),
                slider,
                state.stroke_opacity,
                reveal,
            ) {
                state.set_slider_value(SliderKind::StrokeOpacity, v);
            }
            y += POPOVER_SLIDER_H + SECTION_GAP;
            paint_title_row(ui, x, y, content_w, "Color", None, style);
            y += POPOVER_TITLE_H + TITLE_CONTENT_GAP;
            if let Some((action, color)) = paint_color_row(
                ui,
                "stroke-pop",
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, POPOVER_SWATCH_ROW_H)),
                &MARKUP_POPOVER_COLORS,
                Some(state.stroke_color),
                false,
                style,
            ) {
                state.apply_color_action(action, color);
            }
        }
        PopoverKind::Shape => {
            paint_title_row(ui, x, y, content_w, "Border Color", None, style);
            y += POPOVER_TITLE_H + TITLE_CONTENT_GAP;
            if let Some((action, color)) = paint_color_row(
                ui,
                "shape-border",
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, POPOVER_SWATCH_ROW_H)),
                &SHAPE_STROKE_COLORS,
                Some(state.shape_color),
                true,
                style,
            ) {
                state.apply_color_action(action, color);
            }
            y += POPOVER_SWATCH_ROW_H + SECTION_GAP;
            paint_title_row(ui, x, y, content_w, "Fill Color", None, style);
            y += POPOVER_TITLE_H + TITLE_CONTENT_GAP;
            if let Some((action, color)) = paint_color_row(
                ui,
                "shape-fill",
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, POPOVER_SWATCH_ROW_H)),
                &SHAPE_FILL_COLORS,
                state.shape_fill,
                true,
                style,
            ) {
                state.apply_color_action(action, color);
            }
            y += POPOVER_SWATCH_ROW_H + SECTION_GAP;
            paint_title_row(
                ui,
                x,
                y,
                content_w,
                "Line Width",
                Some(format!("{} pt", state.shape_width.round() as i32)),
                style,
            );
            y += POPOVER_TITLE_H + TITLE_CONTENT_GAP;
            let slider =
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(content_w, POPOVER_SLIDER_H));
            if let Some(v) = paint_slider(
                ui,
                ui.make_persistent_id("popover-shape-width"),
                slider,
                (state.shape_width - 1.0) / 29.0,
                reveal,
            ) {
                state.set_slider_value(SliderKind::ShapeWidth, 1.0 + v * 29.0);
            }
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
            let icon_rect = snapped_icon_rect(
                ui.ctx(),
                Pos2::new(
                    button_rect.min.x + 10.0 + ICON * 0.5,
                    button_rect.center().y,
                ),
                ICON,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapped_icon_rect_aligns_to_physical_pixels() {
        let ctx = Context::default();
        ctx.set_pixels_per_point(2.0);
        let rect = snapped_icon_rect(&ctx, Pos2::new(100.37, 31.24), ICON_SIZE);
        assert!((rect.min.x * 2.0 - (rect.min.x * 2.0).round()).abs() < 1e-4);
        assert!((rect.min.y * 2.0 - (rect.min.y * 2.0).round()).abs() < 1e-4);
        assert!((rect.width() - ICON_SIZE).abs() < 1e-4);
    }

    #[test]
    fn markup_property_popover_follows_gpui_trigger_rules() {
        let anchor = Rect::from_min_size(Pos2::ZERO, Vec2::new(34.0, 44.0));
        let mut state = WorkToolbarState::default();
        // First selection of a text-markup tool opens the colour popover.
        state.main_button_clicked(WorkGroup::TextMarkup, MarkupTool::Highlight, anchor);
        assert_eq!(state.popover, Some(PopoverKind::MarkupColor));
        assert_eq!(state.markup_tool(), MarkupTool::Highlight);
        // Reclick on the active tool toggles it off.
        state.main_button_clicked(WorkGroup::TextMarkup, MarkupTool::Highlight, anchor);
        assert_eq!(state.popover, None);
        // Reclick again reopens it.
        state.main_button_clicked(WorkGroup::TextMarkup, MarkupTool::Highlight, anchor);
        assert_eq!(state.popover, Some(PopoverKind::MarkupColor));
        // Opening a group menu hides the property popover.
        state.toggle_menu(WorkGroup::TextMarkup, anchor);
        assert_eq!(state.popover, None);
        assert_eq!(state.group_menu, Some(WorkGroup::TextMarkup));
    }

    #[test]
    fn stroke_popover_follows_gpui_trigger_rules() {
        let anchor = Rect::from_min_size(Pos2::ZERO, Vec2::new(42.0, 42.0));
        let mut state = WorkToolbarState::default();
        state.stroke_button_clicked(MarkupTool::Pen, anchor);
        assert_eq!(state.popover, Some(PopoverKind::Stroke));
        // Switching to the shape group shows the shape popover instead.
        state.main_button_clicked(WorkGroup::Shape, MarkupTool::Rectangle, anchor);
        assert_eq!(state.popover, Some(PopoverKind::Shape));
        assert_eq!(state.markup_color(), (0.9, 0.2, 0.2));
        state.apply_color_action(ColorRowAction::ShapeBorder, Some((0.1, 0.2, 0.3)));
        assert_eq!(state.markup_color(), (0.1, 0.2, 0.3));
    }
}
