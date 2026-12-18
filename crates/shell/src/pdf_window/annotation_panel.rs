//! Anchored annotation editing panel for `PdfWindow`.
//!
//! Mirrors macOS `AnnotationSelectSession` and the subtype-specific panels:
//! the state, colour rows and the panel renderer live here so `pdf_window.rs`
//! only wires the events and owns the actor submissions.

use super::*;

/// State for the anchored panel opened by clicking an existing annotation.
/// Mirrors macOS `AnnotationSelectSession` plus the subtype-specific panels.
#[derive(Clone, Debug)]
pub(super) struct AnnotationPanelState {
    pub(super) snapshot: arc_pdf_engine::AnnotationSnapshot,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) note_draft: String,
    pub(super) note_editing: bool,
    /// Matches Swift `StickyNoteSession`: an empty note is removed when its
    /// panel closes without committed content.
    pub(super) is_empty_note_session: bool,
}

impl PdfWindow {
    pub(super) fn open_annotation_panel(
        &mut self,
        snapshot: arc_pdf_engine::AnnotationSnapshot,
        bounds: Option<Bounds<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let note_draft = snapshot.contents.clone();
        // Bounds may be missing for a page outside the current viewport; the
        // panel still opens using a small fallback anchor.
        let bounds = bounds.unwrap_or_else(|| {
            Bounds::new(
                point(px(24.), px(80.)),
                size(
                    px(snapshot.rect.size.width.max(24.)),
                    px(snapshot.rect.size.height.max(24.)),
                ),
            )
        });
        let is_note = snapshot.subtype == arc_pdf_engine::AnnotationSubtype::Text;
        let is_empty_note_session = is_note && snapshot.contents.trim().is_empty();
        self.annotation_panel = Some(AnnotationPanelState {
            snapshot,
            bounds,
            note_draft,
            // macOS NotePanelController.viewDidAppear makes textView the first
            // responder, so a newly opened note is immediately editable.
            note_editing: is_note,
            is_empty_note_session,
        });
        cx.notify();
    }

    pub(super) fn close_annotation_panel(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.annotation_panel.take() else {
            return;
        };

        // Swift `NotePanelController.viewDidDisappear` saves non-empty content;
        // Swift `StickyNoteSession.cleanup` deletes an annotation whose panel
        // was left empty.
        if panel.snapshot.subtype == arc_pdf_engine::AnnotationSubtype::Text {
            if panel.note_draft.trim().is_empty() && panel.is_empty_note_session {
                let page = panel.snapshot.page;
                let index = panel.snapshot.index;
                let actor = self.actor.clone();
                Self::spawn_actor_op(
                    cx,
                    async move { actor.remove_annotation(page, index).await },
                    Self::annotation_op_done,
                );
            } else if !panel.note_draft.is_empty() && panel.note_draft != panel.snapshot.contents {
                let mut state = Self::annotation_state_from_snapshot(&panel.snapshot);
                state.contents = panel.note_draft.clone();
                self.commit_annotation_state(state, cx);
            }
        }

        self.selected_annotation = None;
        cx.notify();
    }

    pub(super) fn annotation_state_from_snapshot(
        snapshot: &arc_pdf_engine::AnnotationSnapshot,
    ) -> AnnotationState {
        AnnotationState {
            page: snapshot.page,
            index: snapshot.index,
            subtype_raw: snapshot.subtype.as_raw(),
            rect: snapshot.rect,
            color: snapshot.color,
            alpha: snapshot.alpha,
            fill_color: snapshot.fill_color,
            fill_alpha: snapshot.fill_alpha,
            border_width: snapshot.border_width,
            contents: snapshot.contents.clone(),
            title: snapshot.title.clone(),
            name: snapshot.name.clone(),
            date_format: snapshot.date_format.clone(),
            quads: snapshot.quads.clone(),
            shape_type: snapshot.shape_type.clone(),
        }
    }

    pub(super) fn sync_panel_snapshot(&mut self, state: &AnnotationState) {
        if let Some(panel) = self.annotation_panel.as_mut() {
            panel.snapshot.subtype = arc_pdf_engine::AnnotationSubtype::from_raw(state.subtype_raw);
            panel.snapshot.rect = state.rect;
            panel.snapshot.color = state.color;
            panel.snapshot.alpha = state.alpha;
            panel.snapshot.fill_color = state.fill_color;
            panel.snapshot.fill_alpha = state.fill_alpha;
            panel.snapshot.border_width = state.border_width;
            panel.snapshot.contents = state.contents.clone();
            panel.snapshot.title = state.title.clone();
            panel.snapshot.name = state.name.clone();
            panel.snapshot.date_format = state.date_format.clone();
            panel.snapshot.quads = state.quads.clone();
            panel.snapshot.shape_type = state.shape_type.clone();
        }
    }

    pub(super) fn commit_annotation_state(
        &mut self,
        state: AnnotationState,
        cx: &mut Context<Self>,
    ) {
        let actor = self.actor.clone();
        Self::spawn_actor_op(
            cx,
            async move {
                actor
                    .update_annotation(state.page, state.index, state.clone())
                    .await
            },
            Self::annotation_op_done,
        );
    }

    pub(super) fn patch_annotation(
        &mut self,
        patch: impl FnOnce(&mut AnnotationState),
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.annotation_panel.as_ref() else {
            return;
        };
        let mut state = Self::annotation_state_from_snapshot(&panel.snapshot);
        patch(&mut state);
        self.sync_panel_snapshot(&state);
        self.commit_annotation_state(state, cx);
    }

    pub(super) fn apply_annotation_color(
        &mut self,
        color: (f32, f32, f32),
        cx: &mut Context<Self>,
    ) {
        self.patch_annotation(
            |state| {
                state.color = color;
                state.alpha = 1.0;
            },
            cx,
        );
    }

    pub(super) fn apply_annotation_fill(
        &mut self,
        color: Option<(f32, f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        self.patch_annotation(
            |state| {
                state.fill_color = color;
                state.fill_alpha = if color.is_some() { 1.0 } else { 0.0 };
            },
            cx,
        );
    }

    pub(super) fn apply_markup_subtype(&mut self, subtype: MarkupSubtype, cx: &mut Context<Self>) {
        self.patch_annotation(|state| state.subtype_raw = subtype.as_raw(), cx);
    }

    pub(super) fn adjust_annotation_border_width(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.patch_annotation(
            |state| state.border_width = (state.border_width + delta).clamp(0.5, 30.0),
            cx,
        );
    }

    pub(super) fn commit_annotation_note(&mut self, cx: &mut Context<Self>) {
        let Some(contents) = self
            .annotation_panel
            .as_ref()
            .map(|panel| panel.note_draft.clone())
        else {
            return;
        };
        self.patch_annotation(
            |state| {
                state.contents = contents;
            },
            cx,
        );
        if let Some(panel) = self.annotation_panel.as_mut() {
            panel.note_editing = false;
            panel.is_empty_note_session = false;
        }
        cx.notify();
    }

    pub(super) fn delete_selected_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.annotation_panel.as_ref() else {
            return;
        };
        let page = panel.snapshot.page;
        let index = panel.snapshot.index;
        let actor = self.actor.clone();
        self.annotation_panel = None;
        self.selected_annotation = None;
        Self::spawn_actor_op(
            cx,
            async move { actor.remove_annotation(page, index).await },
            Self::annotation_op_done,
        );
    }

    pub(super) fn panel_button(id: &'static str, label: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(hsla(0.0, 0.0, 0.55, 0.35))
            .cursor_pointer()
            .hover(|style| style.bg(hsla(0.0, 0.0, 0.75, 0.45)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(label)
    }

    pub(super) fn annotation_color_row(
        &self,
        prefix: &str,
        _border: Hsla,
        cx: &mut Context<Self>,
    ) -> Div {
        self.annotation_color_row_with_ring(prefix, hsla(0.0, 0.0, 0.667, 0.5), cx)
    }

    pub(super) fn annotation_color_row_with_ring(
        &self,
        prefix: &str,
        selection_ring: Hsla,
        cx: &mut Context<Self>,
    ) -> Div {
        // macOS `Constants.defaultColors` (annotationPanel swatch row).
        const COLORS: [(f32, f32, f32); 6] = [
            (1.0, 0.835, 0.333),   // #FFD543
            (1.0, 0.604, 0.180),   // #FF9A2E
            (1.0, 0.376, 0.376),   // #FF6060
            (0.502, 0.804, 0.231), // #80CD3B
            (0.792, 0.671, 0.976), // #CAABF9
            (0.110, 0.761, 1.0),   // #1CC2FF
        ];
        let current = self
            .annotation_panel
            .as_ref()
            .map(|panel| panel.snapshot.color);
        // ColorSwatchRowView.configure uses a 0.01 sRGB tolerance; a colour
        // that matches no preset selects the custom swatch instead.
        let selected_index = current.and_then(|c| {
            COLORS.iter().position(|v| {
                (c.0 - v.0).abs() < 0.01 && (c.1 - v.1).abs() < 0.01 && (c.2 - v.2).abs() < 0.01
            })
        });
        let custom_color = if selected_index.is_none() {
            current
        } else {
            None
        };
        let hex = |c: (f32, f32, f32)| -> u32 {
            (((c.0 * 255.).round() as u32) << 16)
                | (((c.1 * 255.).round() as u32) << 8)
                | ((c.2 * 255.).round() as u32)
        };
        // macOS selection ring: 3pt outside the 22pt circle, not inside it.
        // NotePanel uses white; other annotation panels use lightGray @ 0.5.
        let outside_ring = || {
            div()
                .absolute()
                .left(px(-3.))
                .top(px(-3.))
                .w(px(28.))
                .h(px(28.))
                .rounded_full()
                .border(px(3.))
                .border_color(selection_ring)
        };
        // ColorSwatchRowView(.annotationPanel): 6 preset circles + custom color
        // button, horizontal padding 12, equal spacers between items.
        let row = div()
            .flex()
            .flex_row()
            .items_center()
            .h(px(40.))
            .px(px(12.));
        let mut row = row;
        let add_swatch = |row: Div, index: usize, color: (f32, f32, f32)| -> Div {
            let id: SharedString = format!("{prefix}-{index}").into();
            let value = color;
            let mut item = div()
                .id(ElementId::Name(id))
                .w(px(22.))
                .h(px(22.))
                .relative()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply_annotation_color(value, cx);
                }));
            if selected_index == Some(index) {
                item = item.child(outside_ring());
            }
            item = item.child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(rgb(hex(value))),
            );
            row.child(item)
        };
        for (index, color) in COLORS.iter().enumerate() {
            row = add_swatch(row, index, *color);
            // Equal spacer between items (macOS uses flexible spacers).
            row = row.child(div().flex_1().h(px(1.)));
        }
        // Custom color button: unselected shows the rainbow gradient; a chosen
        // custom color shows a solid circle, the selection ring and the arrow.
        // Clicking currently keeps the existing colour; a native NSColorPanel
        // is outside GPUI's scope.
        let mut custom = div()
            .id(ElementId::Name(format!("{prefix}-custom").into()))
            .w(px(22.))
            .h(px(22.))
            .relative()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(color) = custom_color {
            custom = custom
                .child(outside_ring())
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .top(px(0.))
                        .w(px(22.))
                        .h(px(22.))
                        .rounded_full()
                        .bg(rgb(hex(color))),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .top(px(0.))
                        .w(px(22.))
                        .h(px(22.))
                        .child(svg().data(ANNOT_COLOR_ARROW_SVG).size(px(22.))),
                );
        } else {
            custom = custom.child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .w(px(22.))
                    .h(px(22.))
                    .child(svg().data(ANNOT_COLOR_WHEEL_SVG).size(px(22.))),
            );
        }
        row.child(custom)
    }

    /// Anchored editing panel opened by a left click on an existing
    /// annotation. Mirrors macOS `AnnotationSelectSession` + the markup, note
    /// and shape panels it dispatches to.
    pub(super) fn render_annotation_panel(
        &self,
        window: &mut Window,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.annotation_panel.as_ref()?;
        let subtype = panel.snapshot.subtype;
        let is_markup = matches!(
            subtype,
            arc_pdf_engine::AnnotationSubtype::Highlight
                | arc_pdf_engine::AnnotationSubtype::Underline
                | arc_pdf_engine::AnnotationSubtype::Squiggly
                | arc_pdf_engine::AnnotationSubtype::Strikeout
        );
        let is_shape = matches!(
            subtype,
            arc_pdf_engine::AnnotationSubtype::Square
                | arc_pdf_engine::AnnotationSubtype::Circle
                | arc_pdf_engine::AnnotationSubtype::Line
        );
        let is_note = subtype == arc_pdf_engine::AnnotationSubtype::Text;
        if !is_markup && !is_shape && !is_note {
            return None;
        }

        let bounds = self
            .reader
            .read(cx)
            .annotation_bounds_for_snapshot(&panel.snapshot)
            .unwrap_or(panel.bounds);
        let vp = window.viewport_size();
        // macOS `BaseAnchoredPanelController.show`: marginOffset = 7 + 12 when
        // an annotation is selected. Vertical clearance uses toolbar 42 + 10.
        const MARGIN: Pixels = px(19.);
        const BUTTON_W: Pixels = px(32.);
        const BUTTON_H: Pixels = px(40.);
        let (width, height) = if is_note {
            (px(272.), px(268.))
        } else if is_shape {
            (px(248.), px(80.))
        } else {
            // macOS markup edit panel width is driven by the toolbar's
            // intrinsic size: 5×32 + (1 + 8 + 8 divider) + 2×32 + 16 insets ≈ 257.
            (px(257.), px(80.))
        };
        let center_x = bounds.origin.x + bounds.size.width / 2.;
        let left = (center_x - width / 2.)
            .max(MARGIN)
            .min((vp.width - width - MARGIN).max(MARGIN));
        let place_above =
            bounds.origin.y + bounds.size.height + MARGIN + height > vp.height - px(52.);
        let top = if place_above {
            (bounds.origin.y - height - MARGIN).max(MARGIN)
        } else {
            bounds.origin.y + bounds.size.height + MARGIN
        };

        // macOS MaterialBackgroundView: tertiaryColor (#EFEFEF / #323232),
        // cornerRadius 10, NO border, shadow radius 4 / opacity 0.35.
        let bg = if dark { rgb(0x32_3232) } else { rgb(0xEF_EFEF) };
        let fg = if dark { rgb(0xFFFFFF) } else { rgb(0x000000) };
        let border = if dark {
            hsla(0.0, 0.0, 1.0, 0.5) // divider tint: white @ 0.5
        } else {
            hsla(0.0, 0.0, 0.0, 0.5) // divider tint: black @ 0.5
        };
        // NotePanelController.configViews paints the panel with the annotation
        // color, independent of light/dark appearance.
        let note_bg = {
            let (r, g, b) = panel.snapshot.color;
            rgb((((r.clamp(0.0, 1.0) * 255.0).round() as u32) << 16)
                | (((g.clamp(0.0, 1.0) * 255.0).round() as u32) << 8)
                | ((b.clamp(0.0, 1.0) * 255.0).round() as u32))
        };
        let icon_button = |id: &'static str, data: &'static [u8]| {
            div()
                .id(ElementId::Name(id.into()))
                .w(BUTTON_W)
                .h(BUTTON_H)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded(px(6.))
                .hover(|style| style.bg(hsla(0.0, 0.0, 0.667, 0.2)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(svg().data(data).size(px(20.)).text_color(fg))
        };
        let mut root = div()
            .id("annotation-panel")
            .absolute()
            .left(left)
            .top(top)
            .w(width)
            .h(height)
            .flex()
            .flex_col()
            .pt(px(6.))
            .rounded(px(10.))
            .bg(if is_note { note_bg } else { bg })
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.35),
                offset: point(px(0.), px(0.)),
                blur_radius: px(10.),
                spread_radius: px(0.),
                inset: false,
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if is_markup {
            root = root
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .h(px(40.))
                        .px(px(8.))
                        .gap(px(2.))
                        .child(
                            icon_button("annot-highlight", ANNOT_HIGHLIGHT_SVG).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.apply_markup_subtype(MarkupSubtype::Highlight, cx)
                                }),
                            ),
                        )
                        .child(
                            icon_button("annot-underline", ANNOT_UNDERLINE_SVG).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.apply_markup_subtype(MarkupSubtype::Underline, cx)
                                }),
                            ),
                        )
                        .child(icon_button("annot-squiggly", ANNOT_SQUIGGLY_SVG).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.apply_markup_subtype(MarkupSubtype::Squiggly, cx)
                            }),
                        ))
                        .child(
                            icon_button("annot-strikeout", ANNOT_STRIKEOUT_SVG).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.apply_markup_subtype(MarkupSubtype::Strikeout, cx)
                                }),
                            ),
                        )
                        .child(
                            icon_button("annot-note", ANNOT_NOTE_SVG).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(panel) = this.annotation_panel.as_mut() {
                                        panel.note_editing = true;
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(div().w(px(1.)).h(px(12.)).mx(px(8.)).bg(border))
                        .child(
                            icon_button("annot-lookup", ANNOT_LOOKUP_SVG).on_click(cx.listener(
                                |this, _, _, _cx| {
                                    let text = this
                                        .annotation_panel
                                        .as_ref()
                                        .map(|panel| panel.snapshot.contents.clone())
                                        .unwrap_or_default();
                                    if !text.is_empty() {
                                        crate::platform::native_lookup(&text);
                                    }
                                },
                            )),
                        )
                        .child(
                            icon_button("annot-translate", ANNOT_TRANSLATE_SVG).on_click(
                                cx.listener(|this, _, _, _cx| {
                                    let text = this
                                        .annotation_panel
                                        .as_ref()
                                        .map(|panel| panel.snapshot.contents.clone())
                                        .unwrap_or_default();
                                    if !text.is_empty() {
                                        crate::platform::native_translate(&text);
                                    }
                                }),
                            ),
                        ),
                )
                .child(self.annotation_color_row("annot-markup-color", border, cx));
        } else if is_shape {
            root = root
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            icon_button("annot-border", ANNOT_BORDER_SVG).on_click(cx.listener(
                                |this, _, _, cx| this.apply_annotation_color((0.0, 0.48, 1.0), cx),
                            )),
                        )
                        .child(
                            icon_button("annot-fill", ANNOT_FILL_SVG).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.apply_annotation_fill(Some((1.0, 0.95, 0.55)), cx)
                                },
                            )),
                        )
                        .child(
                            icon_button("annot-thickness", ANNOT_THICKNESS_SVG).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.adjust_annotation_border_width(1.0, cx)
                                }),
                            ),
                        )
                        .child(div().w(px(1.)).h(px(12.)).mx(px(8.)).bg(border))
                        .child(icon_button("annot-shape-note", ANNOT_NOTE_SVG).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(panel) = this.annotation_panel.as_mut() {
                                    panel.note_editing = true;
                                }
                                cx.notify();
                            }),
                        )),
                )
                .child(self.annotation_color_row("annot-shape-color", border, cx));
        } else {
            let author = if panel.snapshot.title.trim().is_empty() {
                "Admin".to_string()
            } else {
                panel.snapshot.title.clone()
            };
            let mut note_content = div().flex().items_start().gap(px(1.));
            if !panel.note_draft.is_empty() {
                note_content = note_content.child(panel.note_draft.clone());
            }
            if panel.note_editing {
                note_content = note_content.child(
                    div()
                        .w(px(1.5))
                        .h(px(18.))
                        .bg(rgb(0x3B_82F6))
                        .flex_shrink_0(),
                );
            }
            root = root
                .child(self.annotation_color_row_with_ring(
                    "annot-note-color",
                    hsla(0.0, 0.0, 1.0, 1.0),
                    cx,
                ))
                .child(
                    div()
                        .mt(px(6.))
                        .mx(px(16.))
                        .w(px(240.))
                        .h(px(180.))
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(rgb(0xFF_FFFF))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(20.))
                                .text_sm()
                                .text_color(rgb(0x1E_1E1E))
                                .child(author),
                        )
                        .child(div().mt(px(2.)).h(px(0.5)).bg(hsla(0.0, 0.0, 0.0, 0.12)))
                        .child(
                            div()
                                .id("annot-note-text")
                                .mt(px(10.))
                                .flex_1()
                                .text_sm()
                                .text_color(rgb(0x1E_1E1E))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(panel) = this.annotation_panel.as_mut() {
                                        panel.note_editing = true;
                                    }
                                    cx.notify();
                                }))
                                .child(note_content),
                        ),
                )
                .child(
                    div()
                        .mt(px(10.))
                        .px(px(16.))
                        .pb(px(8.))
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .id("annot-delete")
                                .w(px(18.))
                                .h(px(18.))
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.delete_selected_annotation(cx)
                                    }),
                                )
                                .child(
                                    svg()
                                        .data(ANNOT_DELETE_SVG)
                                        .size(px(18.))
                                        .text_color(rgb(0xFF_FFFF)),
                                ),
                        ),
                );
        }
        Some(root.into_any_element())
    }
}
