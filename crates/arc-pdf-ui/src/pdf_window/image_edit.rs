//! Image and link object editing for `PdfWindow`.
//!
//! Mirrors macOS Edit-mode object sessions: hit testing, matrix transforms,
//! z-order and the floating link/image draft panels live here.

use super::*;

impl PdfWindow {
    pub(super) fn image_at(&self, event: &EditActionRequested) -> Option<(arc_pdf_core::PageId, usize)> {
        let page = arc_pdf_core::PageId(event.page as u32);
        let point = Vec2::new(event.x, event.y);
        self.image_objects.iter().find_map(|(key, edit)| {
            if key.0 != page
                || point.x < edit.rect.origin.x
                || point.x > edit.rect.origin.x + edit.rect.size.width
                || point.y < edit.rect.origin.y
                || point.y > edit.rect.origin.y + edit.rect.size.height
            {
                return None;
            }
            Some(*key)
        })
    }

    /// Axis-aligned bounds of a page object's unit-square matrix, including
    /// rotation and flips.
    pub(super) fn object_rect(matrix: arc_pdf_engine::ObjectMatrix) -> Rect {
        let xs = [
            matrix.e,
            matrix.e + matrix.a,
            matrix.e + matrix.c,
            matrix.e + matrix.a + matrix.c,
        ];
        let ys = [
            matrix.f,
            matrix.f + matrix.b,
            matrix.f + matrix.d,
            matrix.f + matrix.b + matrix.d,
        ];
        let left = xs.iter().copied().fold(f32::INFINITY, f32::min);
        let top = ys.iter().copied().fold(f32::INFINITY, f32::min);
        let right = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let bottom = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        Rect::new(left, top, right - left, bottom - top)
    }

    pub(super) fn move_image(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        let Some((start, before)) = self.image_drag else {
            return;
        };
        let Some(key) = self.selected_image else {
            return;
        };
        let delta = Vec2::new(event.x - start.x, event.y - start.y);
        let candidate = arc_pdf_engine::translated(before, delta);
        let unsnapped = Self::object_rect(candidate);
        let snapped = self.reader.read(cx).snap_edit_rect(event.page, unsnapped);
        let correction = Vec2::new(
            snapped.origin.x - unsnapped.origin.x,
            snapped.origin.y - unsnapped.origin.y,
        );
        let after = arc_pdf_engine::translated(candidate, correction);
        let rect = Self::object_rect(after);
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.set_object_matrix(key.0, key.1, after).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if let Some(edit) = window.image_objects.get_mut(&key) {
                        edit.rect = rect;
                        edit.matrix = after;
                    }
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    pub(super) fn transform_selected_image(
        &mut self,
        transform: impl FnOnce(arc_pdf_engine::ObjectMatrix) -> arc_pdf_engine::ObjectMatrix,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.selected_image else {
            return;
        };
        let Some(edit) = self.image_objects.get(&key).cloned() else {
            return;
        };
        let after = transform(edit.matrix);
        if after == edit.matrix {
            return;
        }
        let rect = Self::object_rect(after);
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.set_object_matrix(key.0, key.1, after).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if let Some(edit) = window.image_objects.get_mut(&key) {
                        edit.rect = rect;
                        edit.matrix = after;
                    }
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    pub(super) fn remove_selected_image(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected_image.take() else {
            return;
        };
        let Some(edit) = self.image_objects.get(&key).cloned() else {
            return;
        };
        self.image_drag = None;
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.remove_object(edit, key.1).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.image_objects.remove(&key);
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    pub(super) fn reorder_selected_image(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(key) = self.selected_image else {
            return;
        };
        let to = (key.1 as isize + delta).max(0) as usize;
        if to == key.1 {
            return;
        }
        let rekeyed: Vec<_> = self
            .image_objects
            .iter()
            .filter(|(other, _)| other.0 == key.0)
            .map(|(other, edit)| {
                let index = other.1;
                let next = if index == key.1 {
                    to
                } else if key.1 < index && index <= to {
                    index - 1
                } else if to <= index && index < key.1 {
                    index + 1
                } else {
                    index
                };
                ((key.0, next), edit.clone())
            })
            .collect();
        for (other, _) in rekeyed.iter() {
            self.image_objects.remove(other);
        }
        for (other, edit) in rekeyed {
            self.image_objects.insert(other, edit);
        }
        self.selected_image = Some((key.0, to));
        self.image_drag = None;
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.reorder_object(key.0, key.1, to).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |_, cx| cx.notify());
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    /// Image tool click: pick a JPEG/PNG, then insert it as a page object at
    /// the clicked position with a default 160x120pt frame.
    pub(super) fn begin_image_edit(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose an image".into()),
            extensions: Some(vec!["jpg".into(), "jpeg".into(), "png".into()]),
        });
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        let reader = self.reader.downgrade();
        let page = arc_pdf_core::PageId(event.page as u32);
        let rect = Rect::new(event.x - 80.0, event.y - 60.0, 160.0, 120.0);
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let edit = arc_pdf_engine::ImageEdit {
                page,
                path,
                rect,
                matrix: arc_pdf_engine::matrix_for_rect(rect),
            };
            let Ok(Ok(Some(index))) = actor.create_image(edit.clone()).await else {
                return;
            };
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.image_objects.insert((page, index), edit);
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    /// Link tool click: capture the page point and open the URL draft panel.
    /// Typing updates the buffer; Enter creates the annotation, Esc cancels.
    pub(super) fn begin_link_edit(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        if self.link_url.is_empty() {
            self.link_url = "https://".to_string();
        }
        self.pending_link = Some((arc_pdf_core::PageId(event.page as u32), Vec2::new(event.x, event.y)));
        self.link_panel_open = true;
        cx.notify();
    }

    pub(super) fn cancel_link_edit(&mut self, cx: &mut Context<Self>) {
        if !self.link_panel_open && self.pending_link.is_none() {
            return;
        }
        self.link_panel_open = false;
        self.pending_link = None;
        self.link_url.clear();
        cx.notify();
    }

    pub(super) fn commit_link_edit(&mut self, cx: &mut Context<Self>) {
        let Some((page, point)) = self.pending_link.take() else {
            self.link_panel_open = false;
            return;
        };
        let url = std::mem::take(&mut self.link_url);
        self.link_panel_open = false;
        cx.notify();
        if url.is_empty() || url == "https://" {
            return;
        }
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        let reader = self.reader.downgrade();
        let edit = AnnotationEdit {
            page,
            kind: AnnotationKind::Link,
            rect: Rect::new(point.x - 60.0, point.y - 10.0, 120.0, 20.0),
            points: Vec::new(),
            color: (0.2, 0.45, 0.95),
            opacity: 1.0,
            line_width: 1.0,
            contents: url,
        };
        cx.spawn(async move |_, cx| {
            let _ = actor.create_annotation(edit).await;
            if let Some(reader) = reader.upgrade() {
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    pub(super) fn link_edit_panel(&self) -> Option<AnyElement> {
        if !self.link_panel_open {
            return None;
        }
        let (page, _) = self.pending_link?;
        Some(
            floating_panel("pdf-link-edit-panel", rgb(0x44_888888), px(420.))
                .child(floating_panel_header(format!("New link · p.{}", page.0 + 1)))
                .child(floating_panel_value(self.link_url.clone()))
                .child(floating_panel_hint("Type URL · Enter creates the link · Esc cancels"))
                .into_any_element(),
        )
    }

    pub(super) fn image_edit_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.selected_image?;
        let edit = self.image_objects.get(&key)?;
        Some(
            floating_panel("pdf-image-edit-panel", rgb(0x44_888888), px(460.))
                .child(floating_panel_header(format!(
                    "Image edit · p.{} #{} · {:.0},{:.0} {:.0}x{:.0}",
                    key.0.0 + 1,
                    key.1,
                    edit.rect.origin.x,
                    edit.rect.origin.y,
                    edit.rect.size.width,
                    edit.rect.size.height,
                )))
                .child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(
                            Self::panel_button("pdf-image-rotate-left", "Rotate left").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transform_selected_image(
                                        |matrix| arc_pdf_engine::rotate(matrix, false),
                                        cx,
                                    );
                                }),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-rotate-right", "Rotate right").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transform_selected_image(
                                        |matrix| arc_pdf_engine::rotate(matrix, true),
                                        cx,
                                    );
                                }),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-flip-h", "Flip H").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transform_selected_image(
                                        |matrix| arc_pdf_engine::flip(matrix, true),
                                        cx,
                                    );
                                }),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-flip-v", "Flip V").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transform_selected_image(
                                        |matrix| arc_pdf_engine::flip(matrix, false),
                                        cx,
                                    );
                                }),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-forward", "Forward").on_click(
                                cx.listener(|this, _, _, cx| this.reorder_selected_image(1, cx)),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-backward", "Backward").on_click(
                                cx.listener(|this, _, _, cx| this.reorder_selected_image(-1, cx)),
                            ),
                        )
                        .child(
                            Self::panel_button("pdf-image-delete", "Delete").on_click(
                                cx.listener(|this, _, _, cx| this.remove_selected_image(cx)),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }
}
