//! Tools launcher popover, ported from Arc-macOS `ToolsGridViewController`.
//!
//! Tools is a command popover, not a work mode: its button highlight follows
//! popover visibility, opening it exits Pages, and selecting a task dismisses
//! the popover before dispatching. The task backends (batch/OCR/watermark)
//! are separate migrations, so dispatch is intentionally a seam here.

use super::PdfWindow;
use crate::batch::BatchTask;
use crate::style::{menu_surface, TOOLBAR_BUTTON_SIZE};
use crate::i18n::tr;
use gpui::*;

const TOOLS_POPOVER_WIDTH: Pixels = px(440.);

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
        task: BatchTask,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tools_popover(cx);
        self.exit_pages_mode_if_needed(cx);
        self.dispatch_tools_task(task, cx);
    }

    fn dispatch_tools_task(&mut self, task: BatchTask, _cx: &mut Context<Self>) {
        match task {
            // ArcPDFKit exposes the watermark primitives, but the Rust window
            // still needs the WatermarkViewController workspace before this
            // can open a real editor.
            BatchTask::Watermark => {}
            // BatchWindowController has no Rust equivalent yet; OCR and Merge
            // both launch it from the macOS grid.
            BatchTask::Ocr | BatchTask::Merge => {}
        }
    }

    pub(super) fn render_tools_popover(
        &self,
        dark: bool,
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
        let popover_left = (TOOLBAR_BUTTON_SIZE - TOOLS_POPOVER_WIDTH) / 2.;
        let task_cell = |task: BatchTask| {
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

        menu_surface(
            div()
                .id("pdf-tools-popover")
                .absolute()
                .top(px(36.))
                .left(popover_left)
                .w(TOOLS_POPOVER_WIDTH)
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(12.)),
            dark,
            px(8.),
        )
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
                    .child(task_cell(BatchTask::Ocr))
                    .child(task_cell(BatchTask::Merge))
                    .child(task_cell(BatchTask::Watermark)),
            )
            .into_any_element()
    }
}
