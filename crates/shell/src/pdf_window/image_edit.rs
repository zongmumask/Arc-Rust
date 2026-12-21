//! Image and link object editing for `PdfWindow`.
//!
//! Mirrors macOS Edit-mode object sessions: hit testing, matrix transforms,
//! z-order and the floating link/image draft panels live here.

use super::*;

impl PdfWindow {
    pub(super) fn image_at(
        &self,
        event: &EditActionRequested,
    ) -> Option<(arc_pdf_model::PageId, usize)> {
        let page = arc_pdf_model::PageId(event.page as u32);
        let point = Vec2::new(event.x, event.y);
        let inside = |rect: Rect| {
            point.x >= rect.origin.x
                && point.x <= rect.origin.x + rect.size.width
                && point.y >= rect.origin.y
                && point.y <= rect.origin.y + rect.size.height
        };
        self.image_objects
            .iter()
            .find_map(|(key, edit)| (key.0 == page && inside(edit.rect)).then_some(*key))
            .or_else(|| {
                self.page_images.iter().find_map(|(key, matrix)| {
                    (key.0 == page && inside(Self::object_rect(*matrix))).then_some(*key)
                })
            })
    }

    /// Select an image that already existed in the PDF, using the element
    /// snapshot supplied by the per-page Edit detector.
    pub(super) fn select_page_image(
        &mut self,
        page: arc_pdf_model::PageId,
        index: usize,
        matrix: arc_pdf_engine::ObjectMatrix,
        point: Vec2,
        cx: &mut Context<Self>,
    ) {
        self.page_images.insert((page, index), matrix);
        self.selected_image = Some((page, index));
        self.image_drag = Some((point, matrix));
        let rect = Self::object_rect(matrix);
        self.image_width = rect.size.width;
        self.image_height = rect.size.height;
        self.show_inspector_panel(InspectorPanel::Image, cx);

        // Extract the image's transparent rendered bitmap up front (Swift
        // `ensureImageLoaded`). It becomes the floating overlay once the drag
        // detaches the real object from the page.
        self.image_drag_bitmap = None;
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let extracted = actor
                .extract_image(page, index)
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
            if let (Some(this), Some(raster)) = (weak.upgrade(), extracted) {
                cx.update_entity(&this, |window: &mut Self, _| {
                    window.image_drag_bitmap =
                        Some(arc_pdf_canvas::image_from_raster(&raster));
                });
            }
        })
        .detach();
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

    /// Convert a PDF page-space rect (bottom-left origin) to the reader's
    /// top-left page space, matching `page_element::top_left_rect`.
    fn pdf_rect_to_top_left(rect: Rect, page_height: f32) -> Rect {
        Rect::new(
            rect.origin.x,
            page_height - rect.origin.y - rect.size.height,
            rect.size.width,
            rect.size.height,
        )
    }

    /// Begin detaching the image object on the first drag frame, mirroring
    /// Swift `beginDetachForDrag`: remove the object without destroying it,
    /// regenerate the content stream, then let the page's tiles repaint so the
    /// old-position image disappears before the floating overlay takes over.
    fn begin_image_detach(&mut self, key: (arc_pdf_model::PageId, usize), cx: &mut Context<Self>) {
        if self.image_detached.is_some() {
            return;
        }
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        let reader = self.reader.downgrade();
        cx.spawn(async move |_, cx| {
            let detached = actor
                .detach_image(key.0, key.1)
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                if let Some(token) = detached {
                    // Wait for the new generation produced by the detach, then
                    // drop stale tiles and reveal the floating image in the
                    // same update — mirroring Swift's invalidateContent
                    // completion that runs just before startImageDrag(). This
                    // guarantees the old-position image is gone first.
                    let snapshot = actor
                        .edit_snapshot()
                        .await
                        .ok()
                        .and_then(Result::ok);
                    let overlay = cx.update_entity(&this, |window: &mut Self, cx| {
                        window.image_detached = Some((token, key.1));
                        window.build_drag_overlay(cx)
                    });
                    cx.update_entity(&reader, |view, cx| {
                        if let Some(snapshot) = snapshot {
                            // Invalidate only the tiles covering the detached
                            // image, not the whole document. Keeps every other
                            // page (and the rest of this page) visible with no
                            // flash — Swift's invalidateContentViewRect.
                            let (dirty_page, dirty_rect) = match overlay.as_ref() {
                                Some((_, page, rect)) => (
                                    Some(page.0 as usize),
                                    Some(Rect::new(
                                        rect.origin.x - 4.0,
                                        rect.origin.y - 4.0,
                                        rect.size.width + 8.0,
                                        rect.size.height + 8.0,
                                    )),
                                ),
                                None => (None, None),
                            };
                            view.apply_local_generation(
                                snapshot.content_generation,
                                dirty_page,
                                dirty_rect,
                                cx,
                            );
                        }
                        view.set_image_drag_overlay(overlay, cx);
                    });
                }
            }
        })
        .detach();
    }

    /// Build the floating overlay from the current pending matrix + extracted
    /// bitmap. Returns `None` until a detach is active and the bitmap exists.
    fn build_drag_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<gpui::RenderImage>, arc_pdf_model::PageId, Rect)> {
        self.image_detached?;
        let (key, matrix) = self.image_pending?;
        let image = self.image_drag_bitmap.clone()?;
        let height = self
            .reader
            .read(cx)
            .page_size(key.0.0 as usize)
            .map(|size| size.height)
            .unwrap_or(0.0);
        let rect_tl = Self::pdf_rect_to_top_left(Self::object_rect(matrix), height);
        Some((image, key.0, rect_tl))
    }

    /// Push the floating image to PdfView at the current pending position.
    /// No-op until the object is detached and the bitmap is extracted.
    fn sync_image_drag_overlay(&self, cx: &mut Context<Self>) {
        let overlay = self.build_drag_overlay(cx);
        self.reader.update(cx, |reader, cx| reader.set_image_drag_overlay(overlay, cx));
    }

    pub(super) fn move_image(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        let Some((start, before)) = self.image_drag else {
            return;
        };
        let Some(key) = self.selected_image else {
            return;
        };
        let page_height = self
            .reader
            .read(cx)
            .page_size(event.page)
            .map(|size| size.height)
            .unwrap_or(0.0);
        // `event`/`start` are top-left page points (y down), while the PDF
        // matrix is bottom-left (y up). Flip the vertical delta so the object
        // moves in the same direction as the pointer.
        let delta_tl = Vec2::new(event.x - start.x, event.y - start.y);
        let delta_pdf = Vec2::new(delta_tl.x, -delta_tl.y);
        let candidate = arc_pdf_engine::translated(before, delta_pdf);
        // Snapping works in top-left space, like the detector's element rects.
        let unsnapped_pdf = Self::object_rect(candidate);
        let unsnapped_tl = Self::pdf_rect_to_top_left(unsnapped_pdf, page_height);
        let snapped_tl = self.reader.read(cx).snap_edit_rect(event.page, unsnapped_tl);
        let correction_tl = Vec2::new(
            snapped_tl.origin.x - unsnapped_tl.origin.x,
            snapped_tl.origin.y - unsnapped_tl.origin.y,
        );
        let correction_pdf = Vec2::new(correction_tl.x, -correction_tl.y);
        let after = arc_pdf_engine::translated(candidate, correction_pdf);
        let rect_tl = Self::pdf_rect_to_top_left(Self::object_rect(after), page_height);
        self.image_pending = Some((key, after));

        // First real move: detach the real object so only the overlay shows.
        self.begin_image_detach(key, cx);
        // Dashed outline follows the pointer every frame in top-left page
        // space. The floating image follows once detach completes (Swift only
        // shows the overlay after the tile-repaint completion).
        self.reader.update(cx, |reader, cx| {
            reader.set_edit_selection_rect(key.0, rect_tl, cx);
        });
        self.sync_image_drag_overlay(cx);
    }

    pub(super) fn commit_image_drag(&mut self, cx: &mut Context<Self>) {
        let detached = self.image_detached.take();
        self.image_drag_bitmap = None;
        let Some((key, after)) = self.image_pending.take() else {
            // No movement: a detach may still be in flight only if a drag was
            // started and cancelled; reattach defensively if we have a token.
            if let (Some((token, index)), Some(page_key)) = (detached, self.selected_image) {
                let actor = self.actor.clone();
                let reader = self.reader.downgrade();
                cx.spawn(async move |_, cx| {
                    let _ = actor.reattach_image(page_key.0, token, index).await;
                    if let Some(reader) = reader.upgrade() {
                        cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
                    }
                })
                .detach();
            }
            // Drop the overlay in the no-move path too.
            self.reader.update(cx, |reader, cx| reader.set_image_drag_overlay(None, cx));
            return;
        };
        let rect = Self::object_rect(after);
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        let page = key.0;
        let index = key.1;
        cx.spawn(async move |_, cx| {
            // Reinsert the detached object at its original z-order before
            // writing the new matrix (Swift applyVisualStateToObject).
            if let Some((token, original_index)) = detached {
                let _ = actor.reattach_image(page, token, original_index).await;
            }
            let _ = actor.set_object_matrix(page, index, after).await;
            // Wait for the write-back generation, then invalidate only the
            // tiles around the new image position and clear the overlay in the
            // same update — no whole-page flash, no empty gap.
            let snapshot = actor.edit_snapshot().await.ok().and_then(Result::ok);
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                let dirty_rect_tl = cx.update_entity(&this, |window: &mut Self, cx| {
                    if let Some(edit) = window.image_objects.get_mut(&key) {
                        let height = window
                            .reader
                            .read(cx)
                            .page_size(key.0.0 as usize)
                            .map(|size| size.height)
                            .unwrap_or(0.0);
                        edit.rect = Self::pdf_rect_to_top_left(rect, height);
                        edit.matrix = after;
                    }
                    if window.page_images.contains_key(&key) {
                        window.page_images.insert(key, after);
                    }
                    let height = window
                        .reader
                        .read(cx)
                        .page_size(key.0.0 as usize)
                        .map(|size| size.height)
                        .unwrap_or(0.0);
                    let tl = Self::pdf_rect_to_top_left(rect, height);
                    Rect::new(
                        tl.origin.x - 4.0,
                        tl.origin.y - 4.0,
                        tl.size.width + 8.0,
                        tl.size.height + 8.0,
                    )
                });
                cx.update_entity(&reader, |view, cx| {
                    if let Some(snapshot) = snapshot {
                        view.apply_local_generation(
                            snapshot.content_generation,
                            Some(page.0 as usize),
                            Some(dirty_rect_tl),
                            cx,
                        );
                    } else {
                        view.begin_content_reload(cx);
                    }
                    view.set_image_drag_overlay(None, cx);
                });
                cx.update_entity(&this, |_: &mut Self, cx| cx.notify());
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
        let before = self
            .image_objects
            .get(&key)
            .map(|edit| edit.matrix)
            .or_else(|| self.page_images.get(&key).copied());
        let Some(before) = before else {
            return;
        };
        let after = transform(before);
        if after == before {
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
                    if window.page_images.contains_key(&key) {
                        window.page_images.insert(key, after);
                    }
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    /// Cancel an in-flight image drag: clear the floating overlay and put a
    /// detached object back, so switching tools never loses the image.
    pub(super) fn cancel_image_drag_visuals(&mut self, cx: &mut Context<Self>) {
        self.reader.update(cx, |reader, cx| reader.set_image_drag_overlay(None, cx));
        self.image_drag_bitmap = None;
        if let Some((token, index)) = self.image_detached.take() {
            if let Some((page, _)) = self.selected_image {
                let actor = self.actor.clone();
                let reader = self.reader.downgrade();
                cx.spawn(async move |_, cx| {
                    let _ = actor.reattach_image(page, token, index).await;
                    if let Some(reader) = reader.upgrade() {
                        cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
                    }
                })
                .detach();
            }
        }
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

    /// Apply a new width/height from the Object Size steppers. Mirrors Swift
    /// `imageObjectSizeDidChange`: keep the origin, scale the object matrix.
    pub(super) fn set_selected_image_size(
        &mut self,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.selected_image else {
            return;
        };
        let before = self
            .image_objects
            .get(&key)
            .map(|edit| edit.matrix)
            .or_else(|| self.page_images.get(&key).copied());
        let Some(before) = before else {
            return;
        };
        let after = arc_pdf_engine::scaled(before, width, height);
        if after == before {
            return;
        }
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.set_object_matrix(key.0, key.1, after).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if let Some(edit) = window.image_objects.get_mut(&key) {
                        edit.matrix = after;
                        edit.rect = Self::object_rect(after);
                    }
                    if window.page_images.contains_key(&key) {
                        window.page_images.insert(key, after);
                    }
                    window.image_width = width;
                    window.image_height = height;
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    pub(super) fn adjust_image_size(&mut self, width: bool, delta: f32, cx: &mut Context<Self>) {
        let old_width = self.image_width.max(1.0);
        let old_height = self.image_height.max(1.0);
        let (mut w, mut h) = (old_width, old_height);
        if width {
            w = (w + delta).clamp(1.0, 10000.0);
            if self.image_aspect_locked {
                h = (w * old_height / old_width).clamp(1.0, 10000.0);
            }
        } else {
            h = (h + delta).clamp(1.0, 10000.0);
            if self.image_aspect_locked {
                w = (h * old_width / old_height).clamp(1.0, 10000.0);
            }
        }
        self.image_width = w;
        self.image_height = h;
        self.set_selected_image_size(w, h, cx);
    }

    pub(super) fn set_selected_image_z(&mut self, to: usize, cx: &mut Context<Self>) {
        let Some(key) = self.selected_image else {
            return;
        };
        let count = self
            .image_objects
            .keys()
            .chain(self.page_images.keys())
            .filter(|other| other.0 == key.0)
            .count()
            .max(1);
        let target = to.min(count - 1);
        let delta = target as isize - key.1 as isize;
        if delta != 0 {
            self.reorder_selected_image(delta, cx);
        }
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
        let page = arc_pdf_model::PageId(event.page as u32);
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
                    window.selected_image = Some((page, index));
                    window.image_width = rect.size.width;
                    window.image_height = rect.size.height;
                    window.show_inspector_panel(InspectorPanel::Image, cx);
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }

    /// Link tool click on blank space: capture the page point and open the URL
    /// draft panel. Typing updates the buffer; Enter creates the annotation.
    pub(super) fn begin_link_edit(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        self.pending_link_state = None;
        if self.link_url.is_empty() {
            self.link_url = "https://".to_string();
        }
        self.pending_link = Some((
            arc_pdf_model::PageId(event.page as u32),
            Vec2::new(event.x, event.y),
        ));
        self.link_panel_open = true;
        self.link_mode = LinkMode::Web;
        self.link_page = event.page;
        self.show_inspector_panel(InspectorPanel::Link, cx);
    }

    /// Link tool click on an existing link annotation: edit its URL in place
    /// instead of stacking a new annotation on top of it.
    pub(super) fn begin_link_edit_existing(
        &mut self,
        event: &EditActionRequested,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let page = arc_pdf_model::PageId(event.page as u32);
        let point = Vec2::new(event.x, event.y);
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let state = actor
                .annotation_state_at(page, index)
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
            let url = state
                .as_ref()
                .filter(|state| !state.contents.is_empty())
                .map(|state| state.contents.clone())
                .unwrap_or_else(|| "https://".to_string());
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.link_url = url;
                    window.pending_link = Some((page, point));
                    window.pending_link_state = state;
                    window.link_panel_open = true;
                    window.link_mode = LinkMode::Web;
                    window.link_page = page.0 as usize;
                    window.show_inspector_panel(InspectorPanel::Link, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn cancel_link_edit(&mut self, cx: &mut Context<Self>) {
        if !self.link_panel_open && self.pending_link.is_none() {
            return;
        }
        self.link_panel_open = false;
        self.pending_link = None;
        self.pending_link_state = None;
        self.link_url.clear();
        self.gray_inspector_panel(cx);
    }

    pub(super) fn commit_link_edit(&mut self, cx: &mut Context<Self>) {
        let Some((page, point)) = self.pending_link.take() else {
            self.link_panel_open = false;
            return;
        };
        let url = std::mem::take(&mut self.link_url);
        let mut state = self.pending_link_state.take();
        self.link_panel_open = false;
        cx.notify();
        if url.is_empty() || url == "https://" {
            return;
        }
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        let reader = self.reader.downgrade();
        cx.spawn(async move |_, cx| {
            if let Some(state) = state.as_mut() {
                state.contents = url;
                let index = state.index;
                let _ = actor.update_annotation(page, index, state.clone()).await;
            } else {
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
                let _ = actor.create_annotation(edit).await;
            }
            if let Some(reader) = reader.upgrade() {
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
            if let Some(this) = weak.upgrade() {
                cx.update_entity(&this, |_, cx| cx.notify());
            }
        })
        .detach();
    }
}
