//! Tools launcher popover, ported from Arc-macOS `ToolsGridViewController`.
//!
//! Tools is a command popover, not a work mode: its button highlight follows
//! popover visibility, opening it exits Pages, and selecting a task dismisses
//! the popover before dispatching. The task backends (batch/OCR/watermark)
//! are separate migrations, so dispatch is intentionally a seam here.

use super::PdfWindow;
use crate::style::{small_shadow, EDIT_WATERMARK_SVG, TOOLS_MERGE_SVG, TOOLS_OCR_SVG};
use arc_pdf_i18n::tr;
use gpui::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolsTask {
    Ocr,
    Merge,
    Watermark,
}

impl ToolsTask {
    fn id(self) -> &'static str {
        match self {
            Self::Ocr => "tools-task-ocr",
            Self::Merge => "tools-task-merge",
            Self::Watermark => "tools-task-watermark",
        }
    }

    fn title_key(self) -> &'static str {
        match self {
            Self::Ocr => "OCR",
            Self::Merge => "tools.merge",
            Self::Watermark => "batch.category.watermark",
        }
    }

    fn icon(self) -> &'static [u8] {
        match self {
            Self::Ocr => TOOLS_OCR_SVG,
            Self::Merge => TOOLS_MERGE_SVG,
            Self::Watermark => EDIT_WATERMARK_SVG,
        }
    }
}

impl PdfWindow {
    /// Mirrors `PDFWindowController.toggleTools`: if shown, dismiss; otherwise
    /// exit Pages and show the transient grid anchored under the toolbar item.
    pub(super) fn toggle_tools(
        &mut self,
        _: &ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tools_popover_open {
            self.close_tools_popover(cx);
            return;
        }
        self.exit_pages_mode_if_needed(cx);
        self.tools_popover_open = true;
        cx.notify();
    }

    pub(super) fn close_tools_popover(&mut self, cx: &mut Context<Self>) {
        if self.tools_popover_open {
            self.tools_popover_open = false;
            cx.notify();
        }
    }

    /// Mirrors `toolsGridDidSelect`: dismiss first, then leave Pages, then
    /// dispatch the selected task.
    pub(super) fn select_tools_task(
        &mut self,
        task: ToolsTask,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tools_popover(cx);
        self.exit_pages_mode_if_needed(cx);
        self.dispatch_tools_task(task, cx);
    }

    fn dispatch_tools_task(&mut self, task: ToolsTask, _cx: &mut Context<Self>) {
        match task {
            // ArcPDFKit exposes the watermark primitives, but the Rust window
            // still needs the WatermarkViewController workspace before this
            // can open a real editor.
            ToolsTask::Watermark => {}
            // BatchWindowController has no Rust equivalent yet; OCR and Merge
            // both launch it from the macOS grid.
            ToolsTask::Ocr | ToolsTask::Merge => {}
        }
    }

    pub(super) fn render_tools_popover(
        &self,
        dark: bool,
        border: Rgba,
        muted: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent: Hsla = rgb(0x0A84FF).into();
        let text: Hsla = if dark {
            rgb(0xE7E7E7).into()
        } else {
            rgb(0x1D1D1F).into()
        };
        let hover_bg = hsla(0.58, 0.9, 0.6, 0.12);
        let hover_border = hsla(0.58, 0.9, 0.6, 0.45);
        let task_cell = |task: ToolsTask| {
            div()
                .id(task.id())
                .w(px(128.))
                .h(px(90.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(if dark {
                    hsla(1., 0., 1., 0.14)
                } else {
                    hsla(0., 0., 0., 0.14)
                })
                .cursor_pointer()
                .hover(move |d| d.bg(hover_bg).border_color(hover_border))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.select_tools_task(task, window, cx);
                    }),
                )
                .child(svg().data(task.icon()).size(px(40.)).text_color(accent))
                .child(
                    div()
                        .max_w(px(108.))
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text)
                        .child(tr(task.title_key()).into_owned()),
                )
        };

        div()
            .id("pdf-tools-popover")
            .absolute()
            .top(px(36.))
            .right(px(0.))
            .w(px(440.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(8.))
            .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
            .border_1()
            .border_color(border)
            .shadow(small_shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(tr("tools.grid.section.document").into_owned()),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(task_cell(ToolsTask::Ocr))
                    .child(task_cell(ToolsTask::Merge))
                    .child(task_cell(ToolsTask::Watermark)),
            )
            .into_any_element()
    }
}
