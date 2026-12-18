//! Markup work-mode toolbar, ported from macOS `MarkupToolbarController`.
//!
//! Rust naming: the Objective-C `MarkupToolbarController` becomes `MarkupToolbar`.
//! A GPUI `Entity` already owns state and renders itself, so no Controller layer
//! is needed. Buttons emit `MarkupToolSelected`, which `PdfWindow` turns into a
//! `markup_style` and a view tool switch.
//!
//! Geometry, grouping, icons and colors follow Quill's Swift implementation:
//! a 42pt floating strip, 10pt below the top of the PDF area, with a centered
//! `tertiaryColor` pill (radius 10) holding icon buttons and three groups.

use crate::style::small_shadow;
use crate::tooltip::TipExt;
use arc_pdf_model::{MarkupStyle, MarkupSubtype};
use gpui::prelude::*;
use gpui::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const SELECT_SVG: &[u8] = include_bytes!("../../../assets/svg/cursor_arrow.svg");
const HAND_SVG: &[u8] = include_bytes!("../../../assets/svg/hand.svg");
const HIGHLIGHT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_highlight.svg");
const STRIKEOUT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_strikeout.svg");
const UNDERLINE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_underline.svg");
const SQUIGGLY_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_squiggly.svg");
const NOTE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");
const PEN_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_pen.svg");
const HIGHLIGHTER_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_highlighter.svg");
const RECTANGLE_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_rectangle.svg");
const CIRCLE_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_circle.svg");
const LINE_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_line.svg");
const ARROW_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_arrow.svg");
const ERASER_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_eraser.svg");
const EMOJI_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_emoji.svg");
const CHEVRON_DOWN_SVG: &[u8] = include_bytes!("../../../assets/svg/chevron_down.svg");
const MORE_SVG: &[u8] = include_bytes!("../../../assets/svg/chevron_forward_2.svg");
const COLOR_WHEEL_SVG: &[u8] = include_bytes!("../../../assets/svg/color_wheel.svg");

const TOOLBAR_HEIGHT: Pixels = px(42.);
const TOOLBAR_TOP_MARGIN: Pixels = px(10.);
const TOOLBAR_SIDE_MARGIN: Pixels = px(2.);
const TOOLBAR_MIN_SIDE_MARGIN: Pixels = px(12.);
const STACK_GAP: f32 = 4.;
const PILL_INSET: Pixels = px(4.);
const BUTTON_SIZE: Pixels = px(42.);
/// `toolbarContentInsets` (6,6,6,6): the hover/selected wash is inset from
/// the button bounds, so it never touches the toolbar pill.
const BUTTON_WASH_SIZE: Pixels = px(30.);
/// `toolButtonGroupInsets` is NSEdgeInsets(top: 8, left: 3, bottom: 8, right: 3).
const GROUP_WASH_SIZE: Pixels = px(28.);
const GROUP_MAIN_WIDTH: Pixels = px(34.);
const GROUP_ARROW_WIDTH: Pixels = px(10.);
const GROUP_HEIGHT: Pixels = px(44.);
const ARROW_HEIGHT: Pixels = px(26.);
const ICON_SIZE: Pixels = px(22.);
const CLEAR_BG: Hsla = hsla(0., 0., 0., 0.);
/// `NSColor.lightGray.withAlphaComponent(0.2)` in Quill.
const HOVER_BG: Hsla = hsla(0., 0., 0.667, 0.2);

// macOS `MarkupColorPopoverController`: 300pt-wide colour+opacity panel.
const POPOVER_WIDTH: Pixels = px(300.);
const POPOVER_INSET: Pixels = px(16.);
const POPOVER_TITLE_H: Pixels = px(18.);
/// Vertical gap between a section title and its control (slider / swatch row).
/// Pixel-measured against macOS @2x: title centre → slider centre is 23pt;
/// with the 18pt title row and 24pt slider this needs ~14pt of visible gap
/// (NSSlider's own internal leading makes it larger than the raw 2pt constant).
const TITLE_CONTENT_GAP: Pixels = px(14.);
/// Gap between one section's control and the next section's title.
const SECTION_GAP: Pixels = px(8.);
const POPOVER_SLIDER_H: Pixels = px(24.);
const POPOVER_SWATCH_SIZE: Pixels = px(24.);
const POPOVER_SWATCH_ROW_H: Pixels = px(38.);
/// MarkupColorPopoverController.colorRowConfig preset colours.
const MARKUP_POPOVER_COLORS: [(f32, f32, f32); 6] = [
    (0.98, 0.82, 0.25), // yellow
    (0.93, 0.26, 0.35), // red
    (0.25, 0.78, 0.72), // teal
    (0.38, 0.55, 0.93), // blue
    (0.55, 0.85, 0.35), // green
    (0.93, 0.55, 0.20), // orange
];
/// ShapePropertyPopoverController.strokeColorRowConfig (showsClearSwatch).
const SHAPE_STROKE_COLORS: [(f32, f32, f32); 5] = [
    (0.98, 0.27, 0.27), // red
    (0.07, 0.07, 0.07), // black
    (0.20, 0.60, 0.95), // blue
    (0.18, 0.75, 0.45), // green
    (0.98, 0.75, 0.15), // yellow
];
/// ShapePropertyPopoverController.fillColorRowConfig (showsClearSwatch).
const SHAPE_FILL_COLORS: [(f32, f32, f32); 5] = [
    (0.98, 0.75, 0.15), // yellow
    (0.98, 0.40, 0.35), // red
    (0.40, 0.75, 0.95), // blue
    (0.45, 0.80, 0.55), // green
    (0.60, 0.55, 0.95), // purple
];

/// One toolbar item. The order mirrors `MarkupToolbarController.setupViews`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkupTool {
    Select,
    Hand,
    Highlight,
    Strikeout,
    Underline,
    Squiggly,
    StickyNote,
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
enum ToolGroup {
    Selection,
    TextMarkup,
    Shape,
    More,
}

/// The four property popovers from macOS `MarkupToolbarController.showPopover`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopoverKind {
    /// Text-markup colour + opacity (MarkupColorPopoverController).
    MarkupColor,
    /// Pen/highlighter preview + line width + opacity + colour
    /// (StrokePropertyPopoverController).
    Stroke,
    /// Shape colour + fill + line width (ShapePropertyPopoverController).
    Shape,
}

/// Which state a shared colour row edits when a swatch is picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorRowAction {
    MarkupColor,
    StrokeColor,
    ShapeBorder,
    ShapeFill,
    /// Clear (transparent) swatch — only meaningful for shape fill/border.
    ShapeBorderClear,
    ShapeFillClear,
}

/// Which state a value slider edits inside a property popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SliderKind {
    MarkupOpacity,
    StrokeOpacity,
    StrokeWidth,
    ShapeWidth,
}

/// NSPopover-style reveal animation: quick ease-out scale + fade from the
/// anchor edge. GPUI has no layer transform, so the popover is scaled by
/// animating its height and translated slightly, with an opacity ramp.
#[derive(Clone, Copy, Debug)]
struct PopoverAnim {
    started: Instant,
    closing: bool,
}
const POPOVER_ANIM_DURATION: Duration = Duration::from_millis(150);

impl MarkupTool {
    /// Tooltip is also the semantic key in Swift (`markupSubtype(for:)`).
    fn tooltip(self) -> &'static str {
        match self {
            Self::Select => "Selection Tool",
            Self::Hand => "Hand Tool",
            Self::Highlight => "Highlight",
            Self::Strikeout => "Strikethrough",
            Self::Underline => "Underline",
            Self::Squiggly => "Squiggly",
            Self::StickyNote => "Sticky Note",
            Self::Pen => "Pen",
            Self::Highlighter => "Highlighter",
            Self::Rectangle => "Rectangle",
            Self::Circle => "Circle",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Eraser => "Eraser",
            Self::Emoji => "Stickers",
        }
    }

    fn icon(self) -> &'static [u8] {
        match self {
            Self::Select => SELECT_SVG,
            Self::Hand => HAND_SVG,
            Self::Highlight => HIGHLIGHT_SVG,
            Self::Strikeout => STRIKEOUT_SVG,
            Self::Underline => UNDERLINE_SVG,
            Self::Squiggly => SQUIGGLY_SVG,
            Self::StickyNote => NOTE_SVG,
            Self::Pen => PEN_SVG,
            Self::Highlighter => HIGHLIGHTER_SVG,
            Self::Rectangle => RECTANGLE_SVG,
            Self::Circle => CIRCLE_SVG,
            Self::Line => LINE_SVG,
            Self::Arrow => ARROW_SVG,
            Self::Eraser => ERASER_SVG,
            Self::Emoji => EMOJI_SVG,
        }
    }

    fn group(self) -> Option<ToolGroup> {
        match self {
            Self::Select | Self::Hand => Some(ToolGroup::Selection),
            Self::Highlight | Self::Strikeout | Self::Underline | Self::Squiggly => {
                Some(ToolGroup::TextMarkup)
            }
            Self::Rectangle | Self::Circle | Self::Line | Self::Arrow => Some(ToolGroup::Shape),
            _ => None,
        }
    }

    /// The four text-markup buttons map to a `MarkupSubtype`, mirroring Swift
    /// `markupSubtype(for:)`.
    pub fn subtype(self) -> Option<MarkupSubtype> {
        match self {
            Self::Highlight => Some(MarkupSubtype::Highlight),
            Self::Strikeout => Some(MarkupSubtype::Strikeout),
            Self::Underline => Some(MarkupSubtype::Underline),
            Self::Squiggly => Some(MarkupSubtype::Squiggly),
            _ => None,
        }
    }
}

impl ToolGroup {
    fn items(self) -> &'static [MarkupTool] {
        match self {
            Self::Selection => &[MarkupTool::Select, MarkupTool::Hand],
            Self::TextMarkup => &[
                MarkupTool::Highlight,
                MarkupTool::Strikeout,
                MarkupTool::Underline,
                MarkupTool::Squiggly,
            ],
            Self::Shape => &[
                MarkupTool::Rectangle,
                MarkupTool::Circle,
                MarkupTool::Line,
                MarkupTool::Arrow,
            ],
            Self::More => &[MarkupTool::Eraser, MarkupTool::Emoji],
        }
    }
}

/// Emitted when a toolbar button is clicked.
#[derive(Clone, Copy, Debug)]
pub struct MarkupToolSelected(pub MarkupTool);

/// Emitted when a sticker glyph is chosen from the emoji palette.
#[derive(Clone, Debug)]
pub struct MarkupStampSelected(pub String);

/// Emitted when the markup colour popover changes its opacity slider.
#[derive(Clone, Copy, Debug)]
pub struct MarkupOpacityChanged(pub f32);

/// Emitted when the markup colour popover picks a preset/custom colour.
#[derive(Clone, Copy, Debug)]
pub struct MarkupColorChanged(pub (f32, f32, f32));

/// Pen/highlighter stroke properties changed in their popover.
#[derive(Clone, Copy, Debug)]
pub struct MarkupStrokeChanged {
    pub color: (f32, f32, f32),
    pub opacity: f32,
    pub line_width: f32,
    pub highlighter: bool,
}

/// Shape properties changed in the shape popover.
#[derive(Clone, Copy, Debug)]
pub struct MarkupShapeChanged {
    pub color: (f32, f32, f32),
    pub fill: Option<(f32, f32, f32)>,
    pub line_width: f32,
}

/// State + view for the markup toolbar. Mirrors Swift's selected-button
/// exclusivity, group variants, responsive collapse and default color.
pub struct MarkupToolbar {
    selected: MarkupTool,
    selection_tool: MarkupTool,
    text_tool: MarkupTool,
    shape_tool: MarkupTool,
    style: MarkupStyle,
    /// Markup annotation opacity (0..1), edited in the colour popover.
    opacity: f32,
    /// Pen/highlighter stroke properties (macOS StrokePropertyPopoverController).
    stroke_color: (f32, f32, f32),
    stroke_width: f32,
    stroke_opacity: f32,
    /// Shape properties (macOS ShapePropertyPopoverController).
    shape_color: (f32, f32, f32),
    shape_fill: Option<(f32, f32, f32)>,
    shape_width: f32,
    open_menu: Option<ToolGroup>,
    /// Which property popover is showing (macOS shows exactly one at a time).
    open_popover: Option<PopoverKind>,
    /// Reveal/dismiss animation state for the property popover.
    popover_anim: Option<PopoverAnim>,
    /// Current 0..1 reveal progress, read by popover renderers.
    popover_reveal_progress: f32,
    open_emoji: bool,
    /// Timestamp of the last mousedown on a toolbar button that toggles a
    /// popover. The popover's on_mouse_down_out fires for that same click
    /// BEFORE the button's click handler; ignoring it there preserves the old
    /// popover state so the click can toggle correctly (macOS handleReclick).
    last_popover_button_down: Option<Instant>,
    /// Selected emoji category index in the sticker panel.
    emoji_category: usize,
    available_width: Pixels,
    /// Eraser and emoji collapse into a More menu when the PDF area is narrow.
    visible_collapsible: usize,
}

impl Default for MarkupToolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl MarkupToolbar {
    pub fn new() -> Self {
        Self {
            selected: MarkupTool::Select,
            selection_tool: MarkupTool::Select,
            text_tool: MarkupTool::Highlight,
            shape_tool: MarkupTool::Rectangle,
            style: MarkupStyle::default(),
            opacity: 1.0,
            // macOS defaults: pen black, width 3; shape red, width 2.
            stroke_color: (0.0, 0.0, 0.0),
            stroke_width: 3.0,
            stroke_opacity: 1.0,
            shape_color: (0.9, 0.2, 0.2),
            shape_fill: None,
            shape_width: 2.0,
            open_menu: None,
            open_popover: None,
            popover_anim: None,
            popover_reveal_progress: 1.0,
            open_emoji: false,
            last_popover_button_down: None,
            emoji_category: 0,
            available_width: px(1200.),
            visible_collapsible: 2,
        }
    }

    pub fn style(&self) -> MarkupStyle {
        self.style
    }

    pub fn selected(&self) -> MarkupTool {
        self.selected
    }

    /// Programmatic selection (e.g. from the Annotate menu), keeping the same
    /// exclusivity as a toolbar click.
    pub fn select(&mut self, tool: MarkupTool, cx: &mut Context<Self>) {
        self.selected = tool;
        match tool.group() {
            Some(ToolGroup::Selection) => self.selection_tool = tool,
            Some(ToolGroup::TextMarkup) => self.text_tool = tool,
            Some(ToolGroup::Shape) => self.shape_tool = tool,
            Some(ToolGroup::More) | None => {}
        }
        if let Some(subtype) = tool.subtype() {
            self.style.subtype = subtype;
        }
        self.open_menu = None;
        self.hide_popover();
        self.open_emoji = false;
        cx.emit(MarkupToolSelected(tool));
        cx.notify();
    }

    /// Called with the width of the PDF area; no `notify` so this can run
    /// inside `PdfWindow::render`.
    pub fn set_available_width(&mut self, width: Pixels) {
        self.available_width = width;
        let available = (width - TOOLBAR_MIN_SIDE_MARGIN * 2.).max(px(0.));
        let mut count = 2;
        while count > 0 && self.required_width(count) > available {
            count -= 1;
        }
        while count < 2 && self.required_width(count + 1) <= available {
            count += 1;
        }
        self.visible_collapsible = count;
    }

    /// Mirrors `BaseToolbarController.requiredWidth()`.
    fn required_width(&self, collapsible: usize) -> Pixels {
        let fixed = px(44.) * 3. + px(42.) * 3.;
        let collapsible_width = px(42. * collapsible as f32);
        let more = if collapsible < 2 { px(28.) } else { px(0.) };
        let items = 6 + collapsible + usize::from(collapsible < 2);
        fixed
            + collapsible_width
            + more
            + px(STACK_GAP * items.saturating_sub(1) as f32)
            + px(STACK_GAP * 2.)
    }

    /// Mark that a popover-toggling button was pressed, so the popover's
    /// on_mouse_down_out can ignore the same click (which fires out-of-order).
    fn mark_popover_button_down(&mut self) {
        self.last_popover_button_down = Some(Instant::now());
    }

    /// Whether a down_out belongs to the button click currently in progress.
    fn is_toggle_button_down_out(&self) -> bool {
        self.last_popover_button_down
            .is_some_and(|t| t.elapsed() < Duration::from_millis(80))
    }

    /// Show a property popover, starting its reveal animation.
    fn show_popover(&mut self, kind: PopoverKind) {
        self.open_popover = Some(kind);
        self.popover_reveal_progress = 0.0;
        self.popover_anim = Some(PopoverAnim {
            started: Instant::now(),
            closing: false,
        });
    }

    /// Hide the popover immediately (NSPopover's dismiss is near-instant).
    fn hide_popover(&mut self) {
        self.open_popover = None;
        self.popover_anim = None;
    }

    /// Current reveal progress 0..1 (ease-out), plus whether still animating.
    fn popover_reveal(&mut self) -> (f32, bool) {
        let Some(anim) = self.popover_anim else {
            return (self.popover_reveal_progress, false);
        };
        if anim.closing {
            return (1.0, false);
        }
        let elapsed = anim.started.elapsed();
        if elapsed >= POPOVER_ANIM_DURATION {
            self.popover_anim = None;
            self.popover_reveal_progress = 1.0;
            return (1.0, false);
        }
        let t = elapsed.as_secs_f32() / POPOVER_ANIM_DURATION.as_secs_f32();
        // ease-out cubic, matching NSAnimationContext.easeOut.
        let eased = 1.0 - (1.0 - t).powi(3);
        self.popover_reveal_progress = eased;
        (eased, true)
    }

    /// macOS `ToolButtonGroup.mainButtonClicked` → `selectButton` /
    /// `handleReclick`: the main button selects the tool, and for property
    /// groups (text markup / shape) toggles the property popover.
    fn main_button_clicked(&mut self, group: ToolGroup, tool: MarkupTool, cx: &mut Context<Self>) {
        let kind = match group {
            ToolGroup::TextMarkup => Some(PopoverKind::MarkupColor),
            ToolGroup::Shape => Some(PopoverKind::Shape),
            _ => None,
        };
        let Some(kind) = kind else {
            self.select(tool, cx);
            return;
        };
        let was_open = self.open_popover == Some(kind);
        let was_active = self.selected == tool;
        let was_open_saved = was_open;
        self.select(tool, cx); // clears popover
                               // `select` clears the popover; re-open per macOS selectButton/handleReclick.
        let next = if was_active {
            // Reclick on the active tool toggles the popover.
            if was_open_saved {
                None
            } else {
                Some(kind)
            }
        } else {
            // First selection shows the property popover.
            Some(kind)
        };
        match next {
            Some(k) => self.show_popover(k),
            None => self.hide_popover(),
        }
        self.open_menu = None;
        cx.notify();
    }

    /// macOS `selectButton`/`handleReclick` for pen/highlighter.
    fn stroke_button_clicked(&mut self, tool: MarkupTool, cx: &mut Context<Self>) {
        let was_open = self.open_popover == Some(PopoverKind::Stroke);
        let was_active = self.selected == tool;
        self.select(tool, cx);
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
            Some(k) => self.show_popover(k),
            None => self.hide_popover(),
        }
        self.open_menu = None;
        cx.notify();
    }

    fn toggle_menu(&mut self, group: ToolGroup, cx: &mut Context<Self>) {
        // The arrow opens the type-switch menu (macOS ToolButtonGroup.showMenu).
        self.hide_popover();
        self.open_menu = if self.open_menu == Some(group) {
            None
        } else {
            Some(group)
        };
        self.open_emoji = false;
        cx.notify();
    }

    /// Change the markup tool colour from the colour popover.
    fn set_markup_color(&mut self, color: (f32, f32, f32), cx: &mut Context<Self>) {
        self.style.color = color;
        self.open_menu = None;
        cx.emit(MarkupColorChanged(color));
        cx.notify();
    }

    /// Change opacity from the colour popover slider (0..1).
    fn set_markup_opacity(&mut self, value: f32, cx: &mut Context<Self>) {
        self.opacity = value.clamp(0.0, 1.0);
        cx.emit(MarkupOpacityChanged(self.opacity));
        cx.notify();
    }

    fn set_stroke_opacity(&mut self, value: f32, cx: &mut Context<Self>) {
        self.stroke_opacity = value.clamp(0.0, 1.0);
        self.emit_stroke_changed(cx);
    }

    fn set_stroke_width(&mut self, value: f32, cx: &mut Context<Self>) {
        // macOS slider range 1..30, integer values.
        self.stroke_width = value.clamp(1.0, 30.0).round();
        self.emit_stroke_changed(cx);
    }

    fn set_shape_width(&mut self, value: f32, cx: &mut Context<Self>) {
        self.shape_width = value.clamp(1.0, 30.0).round();
        self.emit_shape_changed(cx);
    }

    fn set_stroke_color(&mut self, color: (f32, f32, f32), cx: &mut Context<Self>) {
        self.stroke_color = color;
        self.emit_stroke_changed(cx);
    }

    fn set_shape_color(&mut self, color: (f32, f32, f32), cx: &mut Context<Self>) {
        self.shape_color = color;
        self.emit_shape_changed(cx);
    }

    fn set_shape_fill(&mut self, color: Option<(f32, f32, f32)>, cx: &mut Context<Self>) {
        self.shape_fill = color;
        self.emit_shape_changed(cx);
    }

    /// Dispatch a swatch pick from the shared colour row.
    fn apply_color_action(
        &mut self,
        action: ColorRowAction,
        color: Option<(f32, f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        match action {
            ColorRowAction::MarkupColor => self.set_markup_color(color.unwrap(), cx),
            ColorRowAction::StrokeColor => self.set_stroke_color(color.unwrap(), cx),
            ColorRowAction::ShapeBorder => self.set_shape_color(color.unwrap(), cx),
            ColorRowAction::ShapeFill => self.set_shape_fill(color, cx),
            ColorRowAction::ShapeBorderClear => {
                self.shape_color = (0.0, 0.0, 0.0);
                self.emit_shape_changed(cx);
            }
            ColorRowAction::ShapeFillClear => self.set_shape_fill(None, cx),
        }
    }

    fn emit_stroke_changed(&self, cx: &mut Context<Self>) {
        let highlighter = self.selected == MarkupTool::Highlighter;
        cx.emit(MarkupStrokeChanged {
            color: self.stroke_color,
            opacity: self.stroke_opacity,
            line_width: self.stroke_width,
            highlighter,
        });
        cx.notify();
    }

    fn emit_shape_changed(&self, cx: &mut Context<Self>) {
        cx.emit(MarkupShapeChanged {
            color: self.shape_color,
            fill: self.shape_fill,
            line_width: self.shape_width,
        });
        cx.notify();
    }

    fn set_slider_value(&mut self, kind: SliderKind, value: f32, cx: &mut Context<Self>) {
        match kind {
            SliderKind::MarkupOpacity => self.set_markup_opacity(value, cx),
            SliderKind::StrokeOpacity => self.set_stroke_opacity(value, cx),
            SliderKind::StrokeWidth => self.set_stroke_width(value, cx),
            SliderKind::ShapeWidth => self.set_shape_width(value, cx),
        }
    }

    fn toggle_emoji(&mut self, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.hide_popover();
        self.open_emoji = !self.open_emoji;
        if self.open_emoji {
            self.popover_reveal_progress = 0.0;
            self.popover_anim = Some(PopoverAnim {
                started: Instant::now(),
                closing: false,
            });
        }
        cx.notify();
    }

    fn icon_button(
        &self,
        tool: MarkupTool,
        icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected == tool;
        let hover_group: SharedString = format!("markup-tool-{tool:?}").into();
        div()
            .group(hover_group.clone())
            .id(ElementId::Name(format!("markup-tool-{tool:?}").into()))
            .size(BUTTON_SIZE)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tip(tool.tooltip(), None)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Self, _, _, cx| {
                    this.mark_popover_button_down();
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                match tool {
                    MarkupTool::Emoji => this.toggle_emoji(cx),
                    // macOS showPopover: pen/highlighter open the stroke
                    // property popover (toggle on reclick).
                    MarkupTool::Pen | MarkupTool::Highlighter => {
                        this.stroke_button_clicked(tool, cx)
                    }
                    _ => this.select(tool, cx),
                }
            }))
            .child(
                div()
                    .id(ElementId::Name(format!("markup-tool-{tool:?}-wash").into()))
                    .size(BUTTON_WASH_SIZE)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(if selected { HOVER_BG } else { CLEAR_BG })
                    .group_hover(hover_group, |style| style.bg(HOVER_BG))
                    .child(
                        svg()
                            .data(tool.icon())
                            .size(ICON_SIZE)
                            .text_color(icon_color),
                    ),
            )
    }

    fn group_button(
        &self,
        group: ToolGroup,
        current: MarkupTool,
        icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected == current;
        // The arrow opens the type menu for every group (macOS ToolButtonGroup
        // showMenu). The main button owns the property popover.
        let menu_open = self.open_menu == Some(group);
        let color_open =
            group == ToolGroup::TextMarkup && self.open_popover == Some(PopoverKind::MarkupColor);
        let shape_open = group == ToolGroup::Shape && self.open_popover == Some(PopoverKind::Shape);
        let main_id = ElementId::Name(format!("markup-group-{group:?}-main").into());
        let arrow_id = ElementId::Name(format!("markup-group-{group:?}-arrow").into());
        let group_id = ElementId::Name(format!("markup-group-{group:?}").into());
        let main_hover: SharedString = format!("markup-group-{group:?}-main").into();

        div()
            .id(group_id)
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .child(
                div()
                    .group(main_hover.clone())
                    .id(main_id)
                    .w(GROUP_MAIN_WIDTH)
                    .h(GROUP_HEIGHT)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tip(current.tooltip(), None)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.mark_popover_button_down();
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.main_button_clicked(group, current, cx)
                    }))
                    .child(
                        div()
                            .id(ElementId::Name(
                                format!("markup-group-{group:?}-wash").into(),
                            ))
                            .size(GROUP_WASH_SIZE)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(if selected { HOVER_BG } else { CLEAR_BG })
                            .group_hover(main_hover, |style| style.bg(HOVER_BG))
                            .child(
                                svg()
                                    .data(current.icon())
                                    .size(ICON_SIZE)
                                    .text_color(icon_color),
                            ),
                    ),
            )
            .child(
                div()
                    .id(arrow_id)
                    .w(GROUP_ARROW_WIDTH)
                    .h(ARROW_HEIGHT)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .bg(if menu_open { HOVER_BG } else { CLEAR_BG })
                    .hover(|style| style.bg(HOVER_BG))
                    .cursor_pointer()
                    .tip("Expand", None)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(group, cx)))
                    .child(
                        svg()
                            .data(CHEVRON_DOWN_SVG)
                            .w(px(8.))
                            .h(px(4.))
                            .text_color(icon_color),
                    ),
            )
            .when(color_open, |d| {
                let dark = matches!(
                    cx.window_appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                );
                d.child(self.color_popover(dark, icon_color, cx))
            })
            .when(shape_open, |d| {
                let dark = matches!(
                    cx.window_appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                );
                d.child(self.shape_popover(dark, icon_color, cx))
            })
            .when(menu_open, |d| {
                d.child(self.group_menu(group, icon_color, cx, px(46.)))
            })
    }

    /// `NSMenu` equivalent: icon + title + checkmark. macOS pops this above
    /// the group in a separate window; GPUI keeps it inside the app window and
    /// places it just below the pill with `toolbarMenuVerticalSpacing` (2pt).
    fn group_menu(
        &self,
        group: ToolGroup,
        icon_color: Hsla,
        cx: &mut Context<Self>,
        offset: Pixels,
    ) -> impl IntoElement {
        let dark = matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let menu_id = ElementId::Name(format!("markup-menu-{group:?}").into());
        div()
            .id(menu_id)
            .absolute()
            .top(offset)
            .left(px(0.))
            .min_w(px(160.))
            .flex()
            .flex_col()
            .p(px(4.))
            .rounded(px(6.))
            .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
            .border_1()
            .border_color(if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) })
            .shadow(small_shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this: &mut Self, _, _, cx| {
                this.open_menu = None;
                cx.notify();
            }))
            .children(group.items().iter().copied().map(|tool| {
                let item_id = ElementId::Name(format!("markup-menu-item-{tool:?}").into());
                div()
                    .id(item_id)
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(hsla(0., 0., 0., 0.06)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.select(tool, cx)))
                    .child(svg().data(tool.icon()).size(px(16.)).text_color(icon_color))
                    .child(tool.tooltip())
                    .child(div().flex_1())
                    .when(self.selected == tool, |d| d.child("✓"))
            }))
    }

    /// Shared NSSlider-equivalent: track + blue fill + white knob. `fraction`
    /// is 0..1; `kind` decides which state the drag updates.
    fn value_slider(
        &self,
        fraction: f32,
        kind: SliderKind,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let left_cell: Rc<Cell<f32>> = Rc::new(Cell::new(0.));
        let width_cell: Rc<Cell<f32>> = Rc::new(Cell::new(1.));
        let (pc_left, pc_width) = (left_cell.clone(), width_cell.clone());
        let slider_canvas = canvas(
            move |bounds, _, _| {
                let knob_r = 6.0f32;
                pc_left.set(bounds.origin.x.as_f32() + knob_r);
                pc_width.set((bounds.size.width.as_f32() - 2.0 * knob_r).max(1.0));
            },
            move |bounds, _, window, _| {
                let h = bounds.size.height.as_f32();
                let track_y = bounds.origin.y.as_f32() + h / 2.0;
                let knob_r = 6.0f32;
                let track_left = bounds.origin.x.as_f32() + knob_r;
                let track_right = bounds.origin.x.as_f32() + bounds.size.width.as_f32() - knob_r;
                // Round line caps give the slider track its pill/capsule ends
                // (macOS slider ends are semicircles with radius = height/2).
                // NOTE: with_style replaces the whole StrokeOptions, so the
                // line width MUST be set here — Default is 1pt and would
                // otherwise override stroke(px(6.)), making the track thin.
                let round = || {
                    PathStyle::Stroke(StrokeOptions {
                        line_width: 6.0,
                        line_cap: LineCap::Round,
                        ..Default::default()
                    })
                };
                let mut track = PathBuilder::stroke(px(6.)).with_style(round());
                track.move_to(point(px(track_left), px(track_y)));
                track.line_to(point(px(track_right), px(track_y)));
                if let Ok(path) = track.build() {
                    window.paint_path(path, hsla(0., 0., 0.667, 0.25));
                }
                let knob_x = track_left + (track_right - track_left) * fraction;
                // macOS NSSlider: filled track uses the system accent tint
                // (screenshot shows a magenta/pink accent), not the default blue.
                let mut fill = PathBuilder::stroke(px(6.)).with_style(round());
                fill.move_to(point(px(track_left), px(track_y)));
                fill.line_to(point(px(knob_x), px(track_y)));
                if let Ok(path) = fill.build() {
                    window.paint_path(path, rgb(0xF2_4C_90));
                }
                // Big white knob with a soft ring/drop shadow, like NSSlider.
                let big_r = 8.0f32;
                let mut knob_shadow = PathBuilder::fill();
                knob_shadow.move_to(point(px(knob_x + big_r + 1.), px(track_y)));
                knob_shadow.arc_to(
                    point(px(big_r + 1.), px(big_r + 1.)),
                    px(0.),
                    false,
                    true,
                    point(px(knob_x - big_r - 1.), px(track_y)),
                );
                knob_shadow.arc_to(
                    point(px(big_r + 1.), px(big_r + 1.)),
                    px(0.),
                    false,
                    true,
                    point(px(knob_x + big_r + 1.), px(track_y)),
                );
                if let Ok(path) = knob_shadow.build() {
                    window.paint_path(path, hsla(0., 0., 0., 0.15));
                }
                let mut knob = PathBuilder::fill();
                knob.move_to(point(px(knob_x + big_r), px(track_y)));
                knob.arc_to(
                    point(px(big_r), px(big_r)),
                    px(0.),
                    false,
                    true,
                    point(px(knob_x - big_r), px(track_y)),
                );
                knob.arc_to(
                    point(px(big_r), px(big_r)),
                    px(0.),
                    false,
                    true,
                    point(px(knob_x + big_r), px(track_y)),
                );
                if let Ok(path) = knob.build() {
                    window.paint_path(path, rgb(0xFFFFFF));
                }
            },
        );
        let (dl, dw) = (left_cell.clone(), width_cell.clone());
        let (ml, mw) = (left_cell, width_cell);
        div()
            .relative()
            .w(px(POPOVER_WIDTH.as_f32() - 2.0 * POPOVER_INSET.as_f32()))
            .h(POPOVER_SLIDER_H)
            .cursor_pointer()
            .child(slider_canvas)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let v = ((event.position.x.as_f32() - dl.get()) / dw.get()).clamp(0.0, 1.0);
                    let value = match kind {
                        SliderKind::StrokeWidth | SliderKind::ShapeWidth => 1.0 + v * 29.0,
                        _ => v,
                    };
                    this.set_slider_value(kind, value, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    let v = ((event.position.x.as_f32() - ml.get()) / mw.get()).clamp(0.0, 1.0);
                    let value = match kind {
                        SliderKind::StrokeWidth | SliderKind::ShapeWidth => 1.0 + v * 29.0,
                        _ => v,
                    };
                    this.set_slider_value(kind, value, cx);
                }
            }))
    }

    /// A colour swatch with a 3pt selection ring OUTSIDE the colour circle
    /// (macOS ColorSwatchView: ring drawn at radius+1.5, colour stays full size).
    fn swatch_with_ring(&self, color: u32, selected: bool, id: String) -> impl IntoElement {
        let ring = if selected { px(3.) } else { px(0.) };
        div()
            .id(ElementId::Name(id.into()))
            .size(POPOVER_SWATCH_SIZE + ring * 2.)
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(if selected {
                hsla(0., 0., 0.667, 0.5)
            } else {
                hsla(0., 0., 0., 0.)
            })
            .child(
                div()
                    .size(POPOVER_SWATCH_SIZE)
                    .rounded_full()
                    .bg(rgb(color)),
            )
    }

    /// Shared colour-swatch row used by all three property popovers:
    /// optional clear swatch, N preset circles with an outside selection ring,
    /// and the rainbow custom-colour button. `action` decides which state a
    /// pick updates; `prefix` keeps GPUI element IDs unique per popover.
    fn color_row(
        &self,
        colors: &[(f32, f32, f32)],
        selected: Option<(f32, f32, f32)>,
        action: ColorRowAction,
        show_clear: bool,
        prefix: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // macOS ColorSwatchRowView: circles' outer edges align with the
        // section titles. flex_1 centring indents the first circle, so widen
        // by 16pt and shift left by 8pt.
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .ml(px(-8.))
            .w(px(
                POPOVER_WIDTH.as_f32() - 2.0 * POPOVER_INSET.as_f32() + 16.
            ));

        let hex = |c: (f32, f32, f32)| -> u32 {
            (((c.0 * 255.).round() as u32) << 16)
                | (((c.1 * 255.).round() as u32) << 8)
                | ((c.2 * 255.).round() as u32)
        };
        let near = |a: (f32, f32, f32), b: (f32, f32, f32)| -> bool {
            (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05 && (a.2 - b.2).abs() < 0.08
        };

        if show_clear {
            let clear_action = if action == ColorRowAction::ShapeFill {
                ColorRowAction::ShapeFillClear
            } else {
                ColorRowAction::ShapeBorderClear
            };
            row = row.child(
                div()
                    .id(ElementId::Name(format!("{}-clear-cell", prefix).into()))
                    .flex_1()
                    .flex()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        this.apply_color_action(clear_action, None, cx)
                    }))
                    .child(
                        div()
                            .size(POPOVER_SWATCH_SIZE)
                            .rounded_full()
                            .bg(rgb(0xFF_FFFF))
                            .border(px(1.))
                            .border_color(hsla(0., 0., 0., 0.2)),
                    ),
            );
        }

        for color in colors.iter().copied() {
            let value = color;
            let is_selected = selected.is_some_and(|c| near(c, value));
            row = row.child(
                div()
                    .id(ElementId::Name(
                        format!("{}-cell-{}", prefix, hex(value)).into(),
                    ))
                    .flex_1()
                    .flex()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        this.apply_color_action(action, Some(value), cx)
                    }))
                    .child(self.swatch_with_ring(
                        hex(value),
                        is_selected,
                        format!("{}-sw-{}", prefix, hex(value)),
                    )),
            );
        }

        row.child(
            div()
                .flex_1()
                .flex()
                .justify_center()
                .child(self.rainbow_swatch()),
        )
    }

    /// Rainbow custom-colour swatch. GPUI's SVG renderer has no gradient
    /// support, so paint a conic-style colour wheel directly on a canvas
    /// (macOS CustomColorSwatchButton: rainbow gradient + white down chevron).
    fn rainbow_swatch(&self) -> impl IntoElement {
        let size = POPOVER_SWATCH_SIZE.as_f32();
        canvas(
            move |_, _, _| (),
            move |bounds, _, window, _| {
                let cx = bounds.origin.x.as_f32() + size / 2.0;
                let cy = bounds.origin.y.as_f32() + size / 2.0;
                let r = size / 2.0 - 1.0;
                // Rainbow as overlapping colour arcs (segmented conic effect).
                const COLORS: [u32; 6] = [
                    0xFA_F24A, 0xFF_8A2E, 0xFF_3B91, 0x70_78FF, 0x4A_C9FF, 0xB0_FF99,
                ];
                let seg = std::f32::consts::TAU / COLORS.len() as f32;
                for (i, &color) in COLORS.iter().enumerate() {
                    let start = i as f32 * seg;
                    let end = start + seg + 0.06; // slight overlap
                    let mut path = PathBuilder::fill();
                    path.move_to(point(px(cx), px(cy)));
                    path.line_to(point(px(cx + r * start.cos()), px(cy + r * start.sin())));
                    // Approximate the arc with small line segments.
                    let mut a = start;
                    while a < end {
                        a += seg / 5.0;
                        path.line_to(point(px(cx + r * a.cos()), px(cy + r * a.sin())));
                    }
                    path.line_to(point(px(cx), px(cy)));
                    if let Ok(p) = path.build() {
                        let c = rgb(color);
                        window.paint_path(p, c);
                    }
                }
                // White down chevron.
                let mut chevron = PathBuilder::stroke(px(1.5));
                chevron.move_to(point(px(cx - 3.5), px(cy - 1.)));
                chevron.line_to(point(px(cx), px(cy + 2.5)));
                chevron.line_to(point(px(cx + 3.5), px(cy - 1.)));
                if let Ok(p) = chevron.build() {
                    window.paint_path(p, hsla(0., 0., 1., 0.8));
                }
            },
        )
        .size(POPOVER_SWATCH_SIZE)
        .rounded_full()
    }

    /// NSPopover arrow: a small triangle at the top centre pointing up to the
    /// anchor button, drawn on a canvas (anchored popovers always show one).
    fn popover_arrow(&self, light: bool) -> impl IntoElement {
        canvas(
            move |_, _, _| (),
            move |bounds, _, window, _| {
                let cx = bounds.origin.x.as_f32() + bounds.size.width.as_f32() / 2.0;
                let top = bounds.origin.y.as_f32();
                let w = 9.0f32;
                let h = 6.0f32;
                let mut tri = PathBuilder::fill();
                tri.move_to(point(px(cx - w), px(top + h)));
                tri.line_to(point(px(cx), px(top)));
                tri.line_to(point(px(cx + w), px(top + h)));
                tri.close();
                if let Ok(p) = tri.build() {
                    window.paint_path(
                        p,
                        if light {
                            rgb(0xFA_FAFA)
                        } else {
                            rgb(0x3A_3A3C)
                        },
                    );
                }
            },
        )
        .absolute()
        .top(px(-6.))
        .left(px(0.))
        .w(POPOVER_WIDTH)
        .h(px(7.))
    }

    /// Shared popover shell for the property panels: anchored position,
    /// reveal animation, translucent card, soft shadow, arrow and the
    /// click-outside dismiss (which ignores the anchor button's own click).
    fn popover_frame(
        &self,
        id: &'static str,
        dark: bool,
        children: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reveal = self.popover_reveal_progress;
        let separator = if dark {
            hsla(0., 0., 1., 0.2)
        } else {
            hsla(0., 0., 0., 0.2)
        };
        div()
            .id(id)
            .absolute()
            .top(px(46. + (1.0 - reveal) * -6.0))
            .opacity(reveal)
            .left((GROUP_MAIN_WIDTH - POPOVER_WIDTH) / 2.)
            .w(POPOVER_WIDTH)
            .flex()
            .flex_col()
            .px(POPOVER_INSET)
            .py(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(separator)
            // NSPopover translucent material (page text faintly shows through).
            .bg(if dark {
                hsla(0., 0., 0.18, 0.82)
            } else {
                hsla(0., 0., 1., 0.86)
            })
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.28),
                offset: point(px(0.), px(2.)),
                blur_radius: px(12.),
                spread_radius: px(0.),
                inset: false,
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this: &mut Self, _, _, cx| {
                if this.is_toggle_button_down_out() {
                    return;
                }
                this.open_popover = None;
                cx.notify();
            }))
            .child(self.popover_arrow(!dark))
            .children(children)
            .into_any_element()
    }

    /// macOS `MarkupColorPopoverController`: a 300pt panel with an Opacity
    /// slider (0–100%) and a 6-colour swatch row plus custom-colour button.
    fn color_popover(
        &self,
        dark: bool,
        _icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let opacity_pct = (self.opacity * 100.).round() as i32;
        let opacity_value = self.opacity;
        let sel_color = self.style.color;
        let label_color: Hsla = if dark {
            rgb(0x99_9999).into()
        } else {
            rgb(0x6E_6E73).into()
        };
        let value_color: Hsla = if dark {
            rgb(0xFF_FFFF).into()
        } else {
            rgb(0x00_0000).into()
        };

        let slider = self.value_slider(opacity_value, SliderKind::MarkupOpacity, cx);

        let swatch_row = self.color_row(
            &MARKUP_POPOVER_COLORS,
            Some(sel_color),
            ColorRowAction::MarkupColor,
            false,
            "markup-pop",
            cx,
        );

        self.popover_frame(
            "markup-color-popover",
            dark,
            vec![
                // Opacity row: title + value.
                div()
                    .h(POPOVER_TITLE_H)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(label_color)
                            .child("Opacity"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(value_color)
                            .child(format!("{opacity_pct}%")),
                    )
                    .into_any_element(),
                // Gap between section title and its slider.
                div().mt(TITLE_CONTENT_GAP).child(slider).into_any_element(),
                // Color row: title + swatches.
                div()
                    .mt(SECTION_GAP)
                    .h(POPOVER_TITLE_H)
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(label_color)
                            .child("Color"),
                    )
                    .into_any_element(),
                div()
                    .mt(TITLE_CONTENT_GAP)
                    .h(POPOVER_SWATCH_ROW_H)
                    .child(swatch_row)
                    .into_any_element(),
            ],
            cx,
        )
    }

    /// macOS `StrokePropertyPopoverController`: stroke preview + Line Width
    /// (1..30 pt) + Opacity + Color, 300pt wide.
    fn stroke_popover(
        &self,
        dark: bool,
        _icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label_color: Hsla = if dark {
            rgb(0x99_9999).into()
        } else {
            rgb(0x6E_6E73).into()
        };
        let value_color: Hsla = if dark {
            rgb(0xFF_FFFF).into()
        } else {
            rgb(0x00_0000).into()
        };
        let width_pt = self.stroke_width.round() as i32;
        let opacity_pct = (self.stroke_opacity * 100.).round() as i32;
        let sel = self.stroke_color;
        let (cr, cg, cb) = sel;

        // Stroke preview: a wavy line tinted by the current stroke colour.
        let preview_color = hsla(0., 0., 0., 0.);
        let wave = canvas(
            move |_, _, _| (),
            move |bounds, _, window, _| {
                let left = bounds.origin.x.as_f32() + 16.;
                let right = bounds.origin.x.as_f32() + bounds.size.width.as_f32() - 16.;
                let mid = bounds.origin.y.as_f32() + bounds.size.height.as_f32() / 2.;
                let amp = 4.0f32;
                let mut builder = PathBuilder::stroke(px(3.));
                let mut started = false;
                let mut x = left;
                while x <= right {
                    let y = mid + (amp * ((x - left) / 16.0 * std::f32::consts::PI).sin());
                    if !started {
                        builder.move_to(point(px(x), px(y)));
                        started = true;
                    } else {
                        builder.line_to(point(px(x), px(y)));
                    }
                    x += 2.0;
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(
                        path,
                        gpui::Rgba {
                            r: cr,
                            g: cg,
                            b: cb,
                            a: 1.0,
                        },
                    );
                }
            },
        )
        .w(px(POPOVER_WIDTH.as_f32() - 2.0 * POPOVER_INSET.as_f32()))
        .h(px(50.))
        .bg(preview_color);

        let width_slider = self.value_slider(
            (self.stroke_width - 1.0) / 29.0,
            SliderKind::StrokeWidth,
            cx,
        );
        let opacity_slider = self.value_slider(self.stroke_opacity, SliderKind::StrokeOpacity, cx);
        let color_row = self.color_row(
            &MARKUP_POPOVER_COLORS,
            Some(self.stroke_color),
            ColorRowAction::StrokeColor,
            false,
            "stroke-pop",
            cx,
        );

        self.popover_frame(
            "stroke-property-popover",
            dark,
            vec![
                wave.into_any_element(),
                div()
                    .mt(px(8.))
                    .h(POPOVER_TITLE_H)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(label_color)
                            .child("Line Width"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(value_color)
                            .child(format!("{width_pt} pt")),
                    )
                    .into_any_element(),
                div()
                    .mt(TITLE_CONTENT_GAP)
                    .child(width_slider)
                    .into_any_element(),
                div()
                    .mt(SECTION_GAP)
                    .h(POPOVER_TITLE_H)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(label_color)
                            .child("Opacity"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(value_color)
                            .child(format!("{opacity_pct}%")),
                    )
                    .into_any_element(),
                div()
                    .mt(TITLE_CONTENT_GAP)
                    .child(opacity_slider)
                    .into_any_element(),
                div()
                    .mt(SECTION_GAP)
                    .h(POPOVER_TITLE_H)
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(label_color)
                            .child("Color"),
                    )
                    .into_any_element(),
                div()
                    .mt(TITLE_CONTENT_GAP)
                    .h(POPOVER_SWATCH_ROW_H)
                    .child(color_row)
                    .into_any_element(),
            ],
            cx,
        )
    }

    /// macOS `ShapePropertyPopoverController`: Border Color + Fill Color +
    /// Line Width, 300pt wide. Both swatch rows include a clear swatch.
    fn shape_popover(
        &self,
        dark: bool,
        _icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label_color: Hsla = if dark {
            rgb(0x99_9999).into()
        } else {
            rgb(0x6E_6E73).into()
        };
        let value_color: Hsla = if dark {
            rgb(0xFF_FFFF).into()
        } else {
            rgb(0x00_0000).into()
        };
        let width_pt = self.shape_width.round() as i32;
        let border_row = self.color_row(
            &SHAPE_STROKE_COLORS,
            Some(self.shape_color),
            ColorRowAction::ShapeBorder,
            true,
            "shape-border",
            cx,
        );
        let fill_row = self.color_row(
            &SHAPE_FILL_COLORS,
            self.shape_fill,
            ColorRowAction::ShapeFill,
            true,
            "shape-fill",
            cx,
        );
        let width_slider =
            self.value_slider((self.shape_width - 1.0) / 29.0, SliderKind::ShapeWidth, cx);

        self.popover_frame(
            "shape-property-popover",
            dark,
            vec![
                div()
                    .h(POPOVER_TITLE_H)
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(label_color)
                            .child("Border Color"),
                    )
                    .into_any_element(),
                div()
                    .mt(TITLE_CONTENT_GAP)
                    .h(POPOVER_SWATCH_ROW_H)
                    .child(border_row)
                    .into_any_element(),
                div()
                    .mt(SECTION_GAP)
                    .h(POPOVER_TITLE_H)
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(label_color)
                            .child("Fill Color"),
                    )
                    .into_any_element(),
                div()
                    .mt(TITLE_CONTENT_GAP)
                    .h(POPOVER_SWATCH_ROW_H)
                    .child(fill_row)
                    .into_any_element(),
                div()
                    .mt(SECTION_GAP)
                    .h(POPOVER_TITLE_H)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(label_color)
                            .child("Line Width"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(value_color)
                            .child(format!("{width_pt} pt")),
                    )
                    .into_any_element(),
                div()
                    .mt(TITLE_CONTENT_GAP)
                    .child(width_slider)
                    .into_any_element(),
            ],
            cx,
        )
    }

    /// macOS `EmojiStickerPanelController`: 300×420 panel with a capsule
    /// segment header, a 4-column emoji grid and a horizontal category bar.
    /// (Sticker image assets don't exist in the Rust build, so the sticker
    /// segment is represented by the same emoji grid.)
    fn emoji_palette(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const EMOJI_CATEGORIES: &[&[&str]] = &[
            &[
                "😀", "😃", "😄", "😁", "😆", "😅", "🤣", "😂", "🙂", "🙃", "😉", "😊", "😇", "🥰",
                "😍", "🤩", "😘", "😗", "😚", "😙",
            ],
            &[
                "⭐", "❤️", "👍", "🔥", "🎉", "✅", "💡", "🚀", "🌟", "💯", "🙏", "👏", "💪", "👀",
                "🎯", "🏆", "💎", "⚡", "🌈", "☀️",
            ],
            &[
                "🐶", "🐱", "🐭", "🐹", "🐰", "🦊", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸",
                "🐵", "🐔", "🐧", "🐦", "🦄", "🐝",
            ],
            &[
                "🍎", "🍊", "🍋", "🍉", "🍇", "🍓", "🍑", "🥝", "🍅", "🥑", "🍔", "🍕", "🌮", "🍣",
                "🍩", "🎂", "☕", "🍺", "🥗", "🍿",
            ],
        ];
        const CATEGORY_LABELS: &[&str] = &["😀", "⭐", "🐻", "🍎"];
        let dark = matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let cat = self.emoji_category.min(EMOJI_CATEGORIES.len() - 1);
        let emojis = EMOJI_CATEGORIES[cat];

        let mut grid = div().flex().flex_row().flex_wrap().gap(px(8.)).p(px(12.));
        for glyph in emojis {
            let value = (*glyph).to_string();
            grid = grid.child(
                div()
                    .id(ElementId::Name(format!("markup-emoji-{}", value).into()))
                    .size(px(50.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .text_size(px(26.))
                    .cursor_pointer()
                    .hover(|s| s.bg(hsla(0., 0., 0.667, 0.2)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        this.select(MarkupTool::Emoji, cx);
                        cx.emit(MarkupStampSelected(value.clone()));
                    }))
                    .child(*glyph),
            );
        }

        let mut category_bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .px(px(8.));
        for (index, label) in CATEGORY_LABELS.iter().enumerate() {
            let active = index == cat;
            category_bar = category_bar.child(
                div()
                    .id(ElementId::Name(format!("markup-emoji-cat-{index}").into()))
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .text_size(px(16.))
                    .bg(if active {
                        rgb(0x0A_84FF).into()
                    } else {
                        hsla(0., 0., 0.667, 0.1)
                    })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        this.emoji_category = index;
                        cx.notify();
                    }))
                    .child(*label),
            );
        }

        let reveal = self.popover_reveal_progress;
        div()
            .id("markup-emoji-palette")
            .absolute()
            .top(px(46. + (1.0 - reveal) * -6.0))
            .opacity(reveal)
            .right(px((1.0 - reveal) * -6.0))
            .w(px(300.))
            .h(px(420.))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .border_1()
            .border_color(if dark {
                hsla(0., 0., 1., 0.2)
            } else {
                hsla(0., 0., 0., 0.2)
            })
            .bg(if dark { rgb(0x2C_2C2E) } else { rgb(0xFFFFFF) })
            .shadow(small_shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this: &mut Self, _, _, cx| {
                if this.is_toggle_button_down_out() {
                    return;
                }
                this.open_emoji = false;
                cx.notify();
            }))
            // Segment header (capsule): Emoji selected; Stickers uses same grid.
            .child(
                div()
                    .mt(px(8.))
                    .mx(px(12.))
                    .h(px(32.))
                    .rounded(px(16.))
                    .bg(if dark { rgb(0x3A_3A3C) } else { rgb(0xEF_EFEF) })
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .h(px(26.))
                            .mx(px(3.))
                            .rounded(px(13.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if dark { rgb(0x5A_5A5C) } else { rgb(0xFF_FFFF) })
                            .text_size(px(13.))
                            .child("Emoji"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(26.))
                            .mx(px(3.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .text_color(if dark { rgb(0x99_9999) } else { rgb(0x6E_6E73) })
                            .child("Stickers"),
                    ),
            )
            // Emoji grid (flex_1 fills between header and category bar).
            .child(div().mt(px(12.)).flex_1().overflow_hidden().child(grid))
            // Category bar (bottom).
            .child(
                div()
                    .h(px(40.))
                    .bg(if dark { rgb(0x2C_2C2E) } else { rgb(0xF5_F5F7) })
                    .flex()
                    .items_center()
                    .child(category_bar),
            )
    }

    fn more_button(&self, icon_color: Hsla, cx: &mut Context<Self>) -> impl IntoElement {
        let menu_open = self.open_menu == Some(ToolGroup::More);
        div()
            .id("markup-toolbar-more")
            .relative()
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|style| style.bg(HOVER_BG))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                this.toggle_menu(ToolGroup::More, cx);
            }))
            .child(svg().data(MORE_SVG).size(px(13.)).text_color(icon_color))
            .when(menu_open, |d| {
                d.child(self.group_menu(ToolGroup::More, icon_color, cx, px(30.)))
            })
    }
}

impl EventEmitter<MarkupToolSelected> for MarkupToolbar {}
impl EventEmitter<MarkupStampSelected> for MarkupToolbar {}
impl EventEmitter<MarkupOpacityChanged> for MarkupToolbar {}
impl EventEmitter<MarkupColorChanged> for MarkupToolbar {}
impl EventEmitter<MarkupStrokeChanged> for MarkupToolbar {}
impl EventEmitter<MarkupShapeChanged> for MarkupToolbar {}

impl Render for MarkupToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        // ThemeColor.tertiaryColor: 0xEFEFEF (light) / 0x323232 (dark).
        let pill_bg = if dark { rgb(0x323232) } else { rgb(0xEFEFEF) };
        let icon_color: Hsla = if dark {
            rgb(0xFFFFFF).into()
        } else {
            rgb(0x000000).into()
        };
        let collapsible = self.visible_collapsible;
        // Advance the NSPopover-style reveal (ease-out scale + fade).
        let (_, animating) = self.popover_reveal();
        if animating {
            window.request_animation_frame();
        }

        div()
            .id("markup-toolbar-overlay")
            .absolute()
            .top(TOOLBAR_TOP_MARGIN)
            .left(TOOLBAR_SIDE_MARGIN)
            .right(TOOLBAR_SIDE_MARGIN)
            .h(TOOLBAR_HEIGHT)
            .flex()
            .flex_row()
            .justify_center()
            .items_center()
            .child(
                div()
                    .id("markup-toolbar-pill")
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px(PILL_INSET)
                    .rounded(px(10.))
                    .bg(pill_bg)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.group_button(
                        ToolGroup::Selection,
                        self.selection_tool,
                        icon_color,
                        cx,
                    ))
                    .child(self.group_button(ToolGroup::TextMarkup, self.text_tool, icon_color, cx))
                    .child(self.icon_button(MarkupTool::StickyNote, icon_color, cx))
                    .child(
                        div()
                            .relative()
                            .child(self.icon_button(MarkupTool::Pen, icon_color, cx))
                            .when(
                                self.open_popover == Some(PopoverKind::Stroke)
                                    && self.selected == MarkupTool::Pen,
                                |d| {
                                    let dark = matches!(
                                        cx.window_appearance(),
                                        WindowAppearance::Dark | WindowAppearance::VibrantDark
                                    );
                                    d.child(self.stroke_popover(dark, icon_color, cx))
                                },
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .child(self.icon_button(MarkupTool::Highlighter, icon_color, cx))
                            .when(
                                self.open_popover == Some(PopoverKind::Stroke)
                                    && self.selected == MarkupTool::Highlighter,
                                |d| {
                                    let dark = matches!(
                                        cx.window_appearance(),
                                        WindowAppearance::Dark | WindowAppearance::VibrantDark
                                    );
                                    d.child(self.stroke_popover(dark, icon_color, cx))
                                },
                            ),
                    )
                    .child(self.group_button(ToolGroup::Shape, self.shape_tool, icon_color, cx))
                    .when(collapsible > 0, |d| {
                        d.child(self.icon_button(MarkupTool::Eraser, icon_color, cx))
                    })
                    .when(collapsible > 1, |d| {
                        d.child(self.icon_button(MarkupTool::Emoji, icon_color, cx))
                    })
                    .when(collapsible < 2, |d| {
                        d.child(self.more_button(icon_color, cx))
                    })
                    .when(self.open_emoji, |d| d.child(self.emoji_palette(cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{MarkupSubtype, MarkupTool};

    #[test]
    fn text_markup_buttons_map_to_subtypes() {
        assert!(matches!(
            MarkupTool::Highlight.subtype(),
            Some(MarkupSubtype::Highlight)
        ));
        assert!(matches!(
            MarkupTool::Strikeout.subtype(),
            Some(MarkupSubtype::Strikeout)
        ));
        assert!(matches!(
            MarkupTool::Underline.subtype(),
            Some(MarkupSubtype::Underline)
        ));
        assert!(matches!(
            MarkupTool::Squiggly.subtype(),
            Some(MarkupSubtype::Squiggly)
        ));
        assert!(MarkupTool::StickyNote.subtype().is_none());
        assert!(MarkupTool::Select.subtype().is_none());
    }
}
