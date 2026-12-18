//! Fill & Sign signature library popover, mirroring Swift
//! `FillSignSignatureLibraryPopoverController` + `AddSignaturePopoverController`.

use super::*;
use crate::signature_library::rasterize_strokes;
use arc_pdf_model::PageId;
use gpui::{InteractiveElement, ParentElement, StatefulInteractiveElement, Styled};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SignatureSource {
    Typed,
    Draw,
    Image,
}

impl PdfWindow {
    /// Build a placement edit from the currently selected signature. Swift
    /// scales the PNG to height ≤36, width ≤180 and height ≥14.
    pub(super) fn signature_edit_at(
        &self,
        page: PageId,
        x: f32,
        y: f32,
    ) -> Option<arc_pdf_model::FillSignEdit> {
        let bytes = self.signature_library.current_bytes()?;
        let (image_width, image_height) = image::load_from_memory(&bytes)
            .ok()?
            .to_rgba8()
            .dimensions();
        let longest = image_width.max(image_height).max(1) as f32;
        let scale = (180.0_f32 / longest).min(36.0_f32 / image_height.max(1) as f32);
        let size = (image_width as f32 * scale, image_height as f32 * scale);
        Some(arc_pdf_model::FillSignEdit {
            page,
            tool: arc_pdf_model::FillSignTool::Signature,
            rect: Rect::new(x - size.0 / 2.0, y - size.1 / 2.0, size.0, size.1),
            text: String::new(),
            points: Vec::new(),
            color: (0.0, 0.0, 0.0),
            font_size: 0.0,
            image_bytes: Some(bytes),
        })
    }

    pub(super) fn render_signature_popover(
        &self,
        _window: &Window,
        dark: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.signature_popover_open {
            return Vec::new();
        }
        let text: Hsla = rgb(if dark { 0xE7E7E7 } else { 0x1D1D1F }).into();
        let muted: Hsla = rgb(if dark { 0x98989D } else { 0x6E6E73 }).into();
        let mut elements: Vec<AnyElement> = Vec::new();

        let mut items: Vec<AnyElement> = self
            .signature_library
            .items
            .iter()
            .map(|item| {
                let id = item.id.clone();
                let selected = self.signature_library.current.as_deref() == Some(id.as_str());
                div()
                    .id(ElementId::Name(format!("signature-item-{}", id).into()))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(if selected {
                        Hsla::from(rgb(if dark { 0x3A6EA5 } else { 0xD7EAFF }))
                    } else {
                        gpui::hsla(0., 0., 0., 0.)
                    })
                    .text_size(px(13.))
                    .text_color(text)
                    .cursor_pointer()
                    .child(item.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.signature_library.set_current(&id);
                        this.signature_popover_open = false;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        if items.is_empty() {
            items.push(
                div()
                    .px(px(10.))
                    .py(px(12.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("No signatures yet")
                    .into_any_element(),
            );
        }

        elements.push(
            menu_surface(
                div()
                    .id("signature-library-popover")
                    .absolute()
                    .top(px(60.))
                    .left(px(20.))
                    .w(px(220.))
                    .p(px(8.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(10.))
                            .pb(px(8.))
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child("Signatures"),
                    )
                    .children(items)
                    .when(self.signature_library.current.is_some(), |d| {
                        d.child(
                            div()
                                .id("signature-delete-button")
                                .mt(px(6.))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(5.))
                                .text_size(px(12.))
                                .text_color(muted)
                                .cursor_pointer()
                                .child("Delete Selected")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(id) = this.signature_library.current.clone() {
                                        this.signature_library.remove(&id);
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div()
                            .id("signature-add-button")
                            .mt(px(6.))
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .bg(Hsla::from(rgb(if dark { 0x0A84FF } else { 0x007AFF })))
                            .text_size(px(12.))
                            .text_color(Hsla::from(rgb(0xFFFFFF)))
                            .cursor_pointer()
                            .child("Add Signature…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_signature_open = true;
                                this.signature_popover_open = false;
                                this.signature_text.clear();
                                this.signature_draw_points.clear();
                                this.signature_add_image = None;
                                cx.notify();
                            })),
                    ),
                dark,
                px(10.),
            )
            .into_any_element(),
        );

        if self.add_signature_open {
            elements.push(self.render_add_signature_sheet(dark, cx));
        }
        elements
    }

    fn render_add_signature_sheet(&self, dark: bool, cx: &Context<Self>) -> AnyElement {
        let text: Hsla = rgb(if dark { 0xE7E7E7 } else { 0x1D1D1F }).into();
        let muted: Hsla = rgb(if dark { 0x98989D } else { 0x6E6E73 }).into();
        let accent: Hsla = rgb(if dark { 0x0A84FF } else { 0x007AFF }).into();
        let source = self.signature_source;
        let points = self.signature_draw_points.clone();
        let typed = self.signature_text.clone();
        let focus = self.signature_text_focus.clone();

        let source_button = |label: &'static str, kind: SignatureSource| {
            div()
                .id(("signature-source", kind as usize))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(5.))
                .bg(if source == kind {
                    accent
                } else {
                    gpui::hsla(0., 0., 0., 0.)
                })
                .text_size(px(12.))
                .text_color(if source == kind {
                    Hsla::from(rgb(0xFFFFFF))
                } else {
                    text
                })
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.signature_source = kind;
                    if kind == SignatureSource::Typed {
                        window.focus(&this.signature_text_focus.clone(), cx);
                    }
                    cx.notify();
                }))
        };

        menu_surface(
            div()
                .id("add-signature-sheet")
                .absolute()
                .top(px(60.))
                .left(px(250.))
                .w(px(360.))
                .p(px(12.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(source_button("Type", SignatureSource::Typed))
                        .child(source_button("Draw", SignatureSource::Draw))
                        .child(source_button("Image", SignatureSource::Image)),
                )
                .child(
                    div()
                        .mt(px(10.))
                        .h(px(90.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(if dark { 0x3B3B3D } else { 0xD6D6D8 }))
                        .bg(if dark { rgb(0x1C1C1E) } else { rgb(0xF7F7F7) })
                        .when(source == SignatureSource::Typed, |d| {
                            d.flex()
                                .items_center()
                                .px(px(12.))
                                .track_focus(&focus)
                                .cursor_text()
                                .on_key_down(cx.listener(
                                    move |this, event: &gpui::KeyDownEvent, _, cx| {
                                        let key = event.keystroke.key.as_str();
                                        if key == "backspace" {
                                            this.signature_text.pop();
                                        } else if let Some(ch) = event
                                            .keystroke
                                            .key_char
                                            .as_ref()
                                            .and_then(|value| value.chars().next())
                                        {
                                            if !event.keystroke.modifiers.modified() {
                                                this.signature_text.push(ch);
                                            }
                                        }
                                        cx.notify();
                                        cx.stop_propagation();
                                    },
                                ))
                                .child(div().text_size(px(26.)).text_color(text).child(
                                    if typed.is_empty() {
                                        "Type your signature".to_string()
                                    } else {
                                        typed.clone()
                                    },
                                ))
                        })
                        .when(source == SignatureSource::Draw, |d| {
                            d.relative()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                        this.signature_drawing = true;
                                        this.signature_draw_points.push(Vec2::new(
                                            event.position.x.as_f32(),
                                            event.position.y.as_f32(),
                                        ));
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_mouse_move(cx.listener(
                                    |this, event: &MouseMoveEvent, _, cx| {
                                        if this.signature_drawing
                                            && event.pressed_button == Some(MouseButton::Left)
                                        {
                                            this.signature_draw_points.push(Vec2::new(
                                                event.position.x.as_f32(),
                                                event.position.y.as_f32(),
                                            ));
                                            cx.notify();
                                        }
                                    },
                                ))
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(|this, _: &MouseUpEvent, _, cx| {
                                        this.signature_drawing = false;
                                        cx.notify();
                                    }),
                                )
                                .child(gpui::canvas(
                                    |_, _, _| (),
                                    move |_, _, window, _| {
                                        if points.len() < 2 {
                                            return;
                                        }
                                        let mut path = PathBuilder::stroke(px(2.5));
                                        path.move_to(gpui::point(px(points[0].x), px(points[0].y)));
                                        for point in points.iter().skip(1) {
                                            path.line_to(gpui::point(px(point.x), px(point.y)));
                                        }
                                        if let Ok(path) = path.build() {
                                            window.paint_path(path, Hsla::from(rgb(0x000000)));
                                        }
                                    },
                                ))
                        })
                        .when(source == SignatureSource::Image, |d| {
                            d.flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.))
                                .text_color(muted)
                                .child(if self.signature_add_image.is_some() {
                                    "Image chosen"
                                } else {
                                    "Choose an image below"
                                })
                        }),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("signature-choose-image")
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(5.))
                                .border_1()
                                .border_color(Hsla::from(rgb(if dark {
                                    0x3B3B3D
                                } else {
                                    0xC6C6C8
                                })))
                                .text_size(px(12.))
                                .text_color(text)
                                .cursor_pointer()
                                .child("Choose Image…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.choose_signature_image(cx);
                                })),
                        )
                        .child(
                            div()
                                .id("signature-add-commit")
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(5.))
                                .bg(accent)
                                .text_size(px(12.))
                                .text_color(Hsla::from(rgb(0xFFFFFF)))
                                .cursor_pointer()
                                .child("Add")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.commit_new_signature(cx);
                                })),
                        )
                        .child(
                            div()
                                .id("signature-add-cancel")
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(5.))
                                .text_size(px(12.))
                                .text_color(muted)
                                .cursor_pointer()
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.add_signature_open = false;
                                    this.signature_popover_open = true;
                                    cx.notify();
                                })),
                        ),
                ),
            dark,
            px(10.),
        )
        .into_any_element()
    }

    fn choose_signature_image(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a signature image".into()),
            extensions: Some(vec!["png".into(), "jpg".into(), "jpeg".into()]),
        });
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let Ok(bytes) = std::fs::read(path) else {
                return;
            };
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.signature_add_image = Some(bytes);
                    window.signature_source = SignatureSource::Image;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn commit_new_signature(&mut self, cx: &mut Context<Self>) {
        let bytes = match self.signature_source {
            SignatureSource::Typed => {
                let text = self.signature_text.trim();
                if text.is_empty() {
                    return;
                }
                let name = text.to_string();
                match arc_pdf_engine::render_typed_signature(text) {
                    Ok(bytes) => {
                        self.signature_library.add(name, bytes);
                        self.finish_new_signature(cx);
                    }
                    Err(error) => log::error!("[signature] typed render failed: {error}"),
                }
                return;
            }
            SignatureSource::Draw => rasterize_strokes(&self.signature_draw_points),
            SignatureSource::Image => self.signature_add_image.clone(),
        };
        if let Some(bytes) = bytes {
            let name = match self.signature_source {
                SignatureSource::Draw => "Handwritten Signature".to_string(),
                _ => "Signature Image".to_string(),
            };
            self.signature_library.add(name, bytes);
            self.finish_new_signature(cx);
        }
    }

    fn finish_new_signature(&mut self, cx: &mut Context<Self>) {
        self.add_signature_open = false;
        self.signature_popover_open = false;
        self.signature_draw_points.clear();
        self.signature_add_image = None;
        self.signature_text.clear();
        cx.notify();
    }
}
