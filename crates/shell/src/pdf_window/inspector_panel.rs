//! Right-inspector format panels for Edit mode.
//!
//! Layout, grouping and icons follow ArcPDF-macOS `ImageFormatPanelController`
//! and `LinkFormatPanelController`. SVG icons are copied from the macOS
//! Resources/SVG directory; PNG/SF-Symbol-only icons get equivalent SVGs.

use super::*;

const ROTATE_CCW: &[u8] = include_bytes!("../../../../assets/svg/image_rotate_ccw.svg");
const ROTATE_CW: &[u8] = include_bytes!("../../../../assets/svg/rotate_clockwise.svg");
const FLIP_H: &[u8] = include_bytes!("../../../../assets/svg/image_flip_horizontal.svg");
const FLIP_V: &[u8] = include_bytes!("../../../../assets/svg/image_flip_vertical.svg");
const BRING_TO_FRONT: &[u8] = include_bytes!("../../../../assets/svg/bring_to_front.svg");
const BRING_FORWARD: &[u8] = include_bytes!("../../../../assets/svg/bring_forward.svg");
const SEND_BACKWARD: &[u8] = include_bytes!("../../../../assets/svg/send_backward.svg");
const SEND_TO_BACK: &[u8] = include_bytes!("../../../../assets/svg/send_to_back.svg");
const CROP: &[u8] = include_bytes!("../../../../assets/svg/edit_crop.svg");
const EXTRACT: &[u8] = include_bytes!("../../../../assets/svg/export_image.svg");
const REPLACE: &[u8] = include_bytes!("../../../../assets/svg/copy.svg");
const DELETE: &[u8] = include_bytes!("../../../../assets/svg/delete.svg");
const STEPPER_UP: &[u8] = include_bytes!("../../../../assets/svg/stepper_up.svg");
const STEPPER_DOWN: &[u8] = include_bytes!("../../../../assets/svg/stepper_down.svg");
const COPY: &[u8] = include_bytes!("../../../../assets/svg/copy.svg");

const HOVER_BG: Hsla = hsla(0., 0., 0.667, 0.2);

impl PdfWindow {
    pub(super) fn render_inspector_panel(
        &self,
        panel: InspectorPanel,
        dimmed: bool,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match panel {
            InspectorPanel::Text => self.render_text_format_panel(dark, cx),
            InspectorPanel::Image => self.render_image_inspector(dimmed, dark, cx),
            InspectorPanel::Vector => self.render_vector_inspector(dimmed, dark),
            InspectorPanel::Link => self.render_link_inspector(dimmed, dark, cx),
        };
        div()
            .size_full()
            .px(px(16.))
            .pt(px(16.))
            .pb(px(36.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .opacity(if dimmed { 0.45 } else { 1.0 })
            .child(body)
            .into_any_element()
    }

    fn fg(dark: bool) -> Hsla {
        if dark {
            rgb(0xF5F5F7).into()
        } else {
            rgb(0x1D1D1F).into()
        }
    }

    fn muted(dark: bool) -> Hsla {
        if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x6E6E73).into()
        }
    }

    fn surface(dark: bool) -> Hsla {
        if dark {
            rgb(0x434343).into()
        } else {
            rgb(0xFFFFFF).into()
        }
    }

    fn border(dark: bool) -> Hsla {
        if dark {
            rgb(0x3B3B3D).into()
        } else {
            rgb(0xC9CDD4).into()
        }
    }

    fn heading(title: impl IntoElement, dark: bool) -> Div {
        div()
            .h(px(17.))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(Self::muted(dark))
            .child(title)
    }

    fn divider(dark: bool) -> Div {
        div()
            .h(px(9.))
            .flex()
            .items_center()
            .child(div().h(px(1.)).w_full().bg(Self::border(dark)))
    }

    fn svg_icon(data: &'static [u8], size: Pixels, dark: bool) -> Svg {
        svg().data(data).size(size).text_color(Self::fg(dark))
    }

    fn icon_button(id: &'static str, data: &'static [u8], dark: bool) -> Stateful<Div> {
        div()
            .id(id)
            .w(px(56.))
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .hover(|style| style.bg(HOVER_BG))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(Self::svg_icon(data, px(20.), dark))
    }

    fn operation_row(
        id: &'static str,
        data: &'static [u8],
        label: &'static str,
        dark: bool,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(40.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .bg(Self::surface(dark))
            .hover(|style| style.bg(HOVER_BG))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .ml(px(12.))
                    .child(Self::svg_icon(data, px(20.), dark).text_color(Self::muted(dark))),
            )
            .child(
                div()
                    .ml(px(12.))
                    .text_size(px(13.))
                    .text_color(Self::fg(dark))
                    .child(label),
            )
    }

    fn image_stepper(
        id: &'static str,
        value: f32,
        width: bool,
        dimmed: bool,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = Self::fg(dark);
        let muted = Self::muted(dark);
        let surface = Self::surface(dark);
        let border = Self::border(dark);
        let mut stepper = div()
            .id(id)
            .w(px(80.))
            .h(px(28.))
            .flex()
            .items_center()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(surface)
            .child(
                div()
                    .flex_1()
                    .text_center()
                    .text_size(px(13.))
                    .text_color(fg)
                    .child(if value.fract() == 0.0 {
                        format!("{value:.0}")
                    } else {
                        format!("{value:.1}")
                    }),
            );
        if !dimmed {
            stepper = stepper.child(
                div()
                    .w(px(16.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id(format!("{id}-up"))
                            .h(px(14.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|style| style.bg(HOVER_BG))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.adjust_image_size(width, 1.0, cx);
                            }))
                            .child(
                                svg()
                                    .data(STEPPER_UP)
                                    .size(px(8.))
                                    .text_color(muted),
                            ),
                    )
                    .child(
                        div()
                            .id(format!("{id}-down"))
                            .h(px(14.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|style| style.bg(HOVER_BG))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.adjust_image_size(width, -1.0, cx);
                            }))
                            .child(
                                svg()
                                    .data(STEPPER_DOWN)
                                    .size(px(8.))
                                    .text_color(muted),
                            ),
                    ),
            );
        }
        stepper.into_any_element()
    }

    fn render_image_inspector(
        &self,
        dimmed: bool,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self
            .selected_image
            .and_then(|key| {
                self.image_objects
                    .get(&key)
                    .map(|edit| edit.matrix)
                    .or_else(|| self.page_images.get(&key).copied())
            })
            .is_some();
        let mut body = div().flex().flex_col().gap(px(10.));

        if !selected {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(Self::muted(dark))
                .child(tr("formatPanel.image.emptyState"))
                .into_any_element();
        }

        // Object Size
        body = body.child(Self::heading(tr("Object Size"), dark));
        let mut size_row = div()
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(Self::image_stepper(
                "image-width-stepper",
                self.image_width,
                true,
                dimmed,
                dark,
                cx,
            ))
            .child(div().text_size(px(13.)).text_color(Self::muted(dark)).child(":"))
            .child(Self::image_stepper(
                "image-height-stepper",
                self.image_height,
                false,
                dimmed,
                dark,
                cx,
            ));
        let lock = div()
            .id("image-aspect-lock")
            .ml_auto()
            .w(px(28.))
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(if self.image_aspect_locked {
                HOVER_BG
            } else {
                hsla(0., 0., 0., 0.)
            })
            .hover(|style| style.bg(HOVER_BG))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(Self::fg(dark))
                    .child(if self.image_aspect_locked { "🔒" } else { "🔓" }),
            );
        size_row = if dimmed {
            size_row.child(lock)
        } else {
            size_row.child(lock.on_click(cx.listener(|this, _, _, cx| {
                this.image_aspect_locked = !this.image_aspect_locked;
                cx.notify();
            })))
        };
        body = body.child(size_row);

        body = body.child(Self::divider(dark));

        // Rotate & Flip
        body = body.child(Self::heading(tr("Rotate & Flip"), dark));
        let rotations: [(&'static str, &'static [u8], fn(&mut Self, &mut Context<Self>)); 4] = [
            (
                "image-rotate-ccw",
                ROTATE_CCW,
                |this, cx| {
                    this.transform_selected_image(|m| arc_pdf_engine::rotate(m, false), cx)
                },
            ),
            (
                "image-rotate-cw",
                ROTATE_CW,
                |this, cx| this.transform_selected_image(|m| arc_pdf_engine::rotate(m, true), cx),
            ),
            (
                "image-flip-h",
                FLIP_H,
                |this, cx| this.transform_selected_image(|m| arc_pdf_engine::flip(m, true), cx),
            ),
            (
                "image-flip-v",
                FLIP_V,
                |this, cx| this.transform_selected_image(|m| arc_pdf_engine::flip(m, false), cx),
            ),
        ];
        let mut rotate_row = div().h(px(28.)).flex().items_center().justify_between();
        for (id, icon, action) in rotations {
            let button = Self::icon_button(id, icon, dark);
            rotate_row = rotate_row.child(if dimmed {
                button.into_any_element()
            } else {
                button
                    .on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
                    .into_any_element()
            });
        }
        body = body.child(rotate_row);

        body = body.child(Self::divider(dark));

        // Image Operations (crop/extract/replace/delete)
        body = body.child(Self::heading(tr("Image Operations"), dark));
        let operations: [(&'static str, &'static [u8], &'static str); 4] = [
            ("image-crop", CROP, "Crop Image"),
            ("image-extract", EXTRACT, "Extract Image"),
            ("image-replace", REPLACE, "Replace Image"),
            ("image-delete", DELETE, "Delete Image"),
        ];
        for (id, icon, label) in operations {
            let row = Self::operation_row(id, icon, label, dark);
            body = body.child(if dimmed || label != "Delete Image" {
                row.into_any_element()
            } else {
                row.on_click(cx.listener(|this, _, _, cx| {
                    this.remove_selected_image(cx);
                }))
                .into_any_element()
            });
        }

        body = body.child(Self::divider(dark));

        // Arrange Objects
        body = body.child(Self::heading(tr("Arrange Objects"), dark));
        let arrange: [(&'static str, &'static [u8], usize); 4] = [
            ("image-front", BRING_TO_FRONT, 0),
            ("image-forward", BRING_FORWARD, 1),
            ("image-backward", SEND_BACKWARD, 2),
            ("image-back", SEND_TO_BACK, 3),
        ];
        let mut arrange_row = div().h(px(28.)).flex().items_center().justify_between();
        for (id, icon, target) in arrange {
            let button = Self::icon_button(id, icon, dark);
            arrange_row = arrange_row.child(if dimmed {
                button.into_any_element()
            } else {
                button
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_selected_image_z(target, cx);
                    }))
                    .into_any_element()
            });
        }
        body = body.child(arrange_row);

        body.into_any_element()
    }

    fn render_vector_inspector(&self, dimmed: bool, dark: bool) -> AnyElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(Self::heading("VECTOR FORMAT", dark));
        if let Some(key) = self.selected_vector {
            if let Some(matrix) = self.page_vectors.get(&key).copied() {
                let rect = Self::object_rect(matrix);
                body = body.child(
                    div()
                        .text_size(px(13.))
                        .text_color(Self::fg(dark))
                        .child(format!(
                            "Page {} · path {} · {:.0}×{:.0}",
                            key.0.0 + 1,
                            key.1,
                            rect.size.width,
                            rect.size.height
                        )),
                );
                if !dimmed {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(Self::muted(dark))
                            .child("Drag on page to move"),
                    );
                }
            }
        }
        body.into_any_element()
    }

    fn render_link_inspector(
        &self,
        dimmed: bool,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.link_panel_open && self.link_url.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(Self::muted(dark))
                .child(tr("formatPanel.link.emptyState"))
                .into_any_element();
        }

        let mut body = div().flex().flex_col().gap(px(12.));
        let segment = div()
            .id("link-type-segment")
            .h(px(38.))
            .rounded(px(16.))
            .border_1()
            .border_color(Self::border(dark))
            .bg(Self::surface(dark))
            .flex()
            .items_center()
            .p(px(3.))
            .child(
                div()
                    .flex_1()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(14.))
                    .bg(if self.link_mode == LinkMode::Page {
                        if dark { hsla(0., 0., 1., 0.15) } else { rgb(0xFFFFFF).into() }
                    } else {
                        hsla(0., 0., 0., 0.)
                    })
                    .text_size(px(13.))
                    .text_color(Self::fg(dark))
                    .child(tr("link.toPage")),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(14.))
                    .bg(if self.link_mode == LinkMode::Web {
                        if dark { hsla(0., 0., 1., 0.15) } else { rgb(0xFFFFFF).into() }
                    } else {
                        hsla(0., 0., 0., 0.)
                    })
                    .text_size(px(13.))
                    .text_color(Self::fg(dark))
                    .child(tr("link.toWeb")),
            );
        body = body.child(if dimmed {
            segment.into_any_element()
        } else {
            segment
                .on_click(cx.listener(|this, _, _, cx| {
                    this.link_mode = match this.link_mode {
                        LinkMode::Page => LinkMode::Web,
                        LinkMode::Web => LinkMode::Page,
                    };
                    if this.link_mode == LinkMode::Web && this.link_url.is_empty() {
                        this.link_url = "https://".into();
                    }
                    cx.notify();
                }))
                .into_any_element()
        });

        match self.link_mode {
            LinkMode::Page => {
                let total = self.reader.read(cx).page_count();
                let page = self.link_page.min(total.saturating_sub(1));
                body = body
                    .child(Self::heading("Destination", dark))
                    .child(
                        div()
                            .w(px(160.))
                            .h(px(224.))
                            .rounded(px(8.))
                            .bg(Self::surface(dark))
                            .border_1()
                            .border_color(Self::border(dark))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .w(px(14.))
                                    .h(px(14.))
                                    .rounded_full()
                                    .bg(rgb(0xFF3B30))
                                    .border_2()
                                    .border_color(rgb(0xFFFFFF)),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(Self::fg(dark))
                                    .child(format!("Page {}", page + 1)),
                            ),
                    )
                    .child(
                        div()
                            .h(px(28.))
                            .w(px(160.))
                            .rounded(px(18.))
                            .bg(Self::surface(dark))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .text_color(if page == 0 {
                                        Self::muted(dark)
                                    } else {
                                        Self::fg(dark)
                                    })
                                    .child("‹"),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(Self::fg(dark))
                                    .child(format!("{} / {}", page + 1, total)),
                            )
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .text_color(if page + 1 >= total {
                                        Self::muted(dark)
                                    } else {
                                        Self::fg(dark)
                                    })
                                    .child("›"),
                            ),
                    );
            }
            LinkMode::Web => {
                body = body
                    .child(
                        div()
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(Self::muted(dark))
                                    .child(tr("link.addressTitle")),
                            )
                            .child(
                                div()
                                    .id("link-copy")
                                    .size(px(22.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|style| style.bg(HOVER_BG))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            this.link_url.clone(),
                                        ));
                                    }))
                                    .child(Self::svg_icon(COPY, px(16.), dark)),
                            ),
                    )
                    .child(
                        div()
                            .id("link-address-input")
                            .h(px(160.))
                            .rounded(px(8.))
                            .bg(Self::surface(dark))
                            .border_1()
                            .border_color(Self::border(dark))
                            .p(px(12.))
                            .text_size(px(14.))
                            .text_color(Self::fg(dark))
                            .child(self.link_url.clone()),
                    );
            }
        }
        body.into_any_element()
    }
}
