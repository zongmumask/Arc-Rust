//! egui Edit-mode object sessions: page elements, links, form fields and
//! reversible object mutations. Mirrors old GPUI `image_edit.rs`,
//! `vector_edit.rs`, `tool_state.rs` and Fill & Sign form handling.

use arc_pdf_edit::{ObjectMatrix, PageElement, PageElementKind};
use arc_pdf_model::{PageId, Vec2};
use arc_pdf_worker::{ActorError, PdfiumActor};
use egui::{Color32, Context, Pos2, Rect, Ui, Vec2 as EguiVec2};
use futures::channel::oneshot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectAction {
    RotateCw,
    RotateCcw,
    FlipHorizontal,
    FlipVertical,
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
    Delete,
    ExtractImage,
    ReplaceImage,
    ApplyLink,
    DetachImage,
    ReattachImage,
}

#[derive(Clone)]
pub enum ObjectStatus {
    Image(std::sync::Arc<arc_pdfium::Raster>),
}

pub struct ObjectEditState {
    elements: Vec<PageElement>,
    element_rx: Option<oneshot::Receiver<Result<Vec<PageElement>, ActorError>>>,
    loaded_page: Option<usize>,
    selected: Option<(usize, usize)>,
    matrix: Option<ObjectMatrix>,
    links: Vec<arc_pdfium::LinkSnapshot>,
    link_rx: Option<oneshot::Receiver<Result<Vec<arc_pdfium::LinkSnapshot>, ActorError>>>,
    link_pages: Vec<PageId>,
    form_field: Option<arc_pdfium::FormFieldInfo>,
    form_page: Option<PageId>,
    form_rx: Option<oneshot::Receiver<Result<Option<arc_pdfium::FormFieldInfo>, ActorError>>>,
    form_editor: Option<(PageId, Vec2, String)>,
    detach_token: Option<(usize, usize)>,
    detached_image_token: Option<usize>,
    link_url: String,
    link_page: usize,
    drag: Option<(usize, usize, Vec2, ObjectMatrix)>,
    pending: Vec<Box<dyn FnMut() -> Option<Result<(), ActorError>> + Send>>,
    image_rx: Option<oneshot::Receiver<Result<Option<arc_pdfium::Raster>, ActorError>>>,
    paragraph_rx: Option<oneshot::Receiver<Result<Option<arc_pdf_edit::ParagraphSnapshot>, ActorError>>>,
    snapshot_rx: Option<oneshot::Receiver<Result<arc_pdf_worker::EditSnapshot, ActorError>>>,
    status: Option<String>,
    pub pending_inspector: Option<crate::inspector::InspectorPanel>,
    pub pending_action: Option<ObjectAction>,
}

impl Default for ObjectEditState {
    fn default() -> Self {
        Self {
            elements: Vec::new(),
            element_rx: None,
            loaded_page: None,
            selected: None,
            matrix: None,
            links: Vec::new(),
            link_rx: None,
            link_pages: Vec::new(),
            form_field: None,
            form_page: None,
            form_rx: None,
            form_editor: None,
            detach_token: None,
            detached_image_token: None,
            link_url: String::new(),
            link_page: 0,
            drag: None,
            pending: Vec::new(),
            image_rx: None,
            paragraph_rx: None,
            snapshot_rx: None,
            status: None,
            pending_inspector: None,
            pending_action: None,
        }
    }
}

impl ObjectEditState {
    fn push<T: Send + 'static>(&mut self, mut rx: oneshot::Receiver<Result<T, ActorError>>) {
        self.pending.push(Box::new(move || match rx.try_recv() {
            Ok(Some(Ok(_))) => Some(Ok(())),
            Ok(Some(Err(error))) => Some(Err(error)),
            Ok(None) => None,
            Err(_) => None,
        }));
    }

    pub fn request_page(&mut self, actor: &PdfiumActor, page: usize) {
        if self.loaded_page == Some(page) || self.element_rx.is_some() {
            return;
        }
        self.element_rx = Some(actor.extract_elements(PageId(page as u32)));
        self.link_pages = vec![PageId(page as u32)];
        self.link_rx = Some(actor.links(self.link_pages.clone()));
        self.loaded_page = Some(page);
    }

    pub fn poll(&mut self, ctx: &Context, actor: &PdfiumActor) -> Option<ObjectStatus> {
        let mut result = None;
        if let Some(mut rx) = self.element_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(elements))) => {
                    self.elements = elements;
                    ctx.request_repaint();
                }
                Ok(None) => self.element_rx = Some(rx),
                Ok(Some(Err(error))) => self.status = Some(format!("Element query failed: {error}")),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.link_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(links))) => {
                    self.links = links;
                    ctx.request_repaint();
                }
                Ok(None) => self.link_rx = Some(rx),
                Ok(Some(Err(error))) => self.status = Some(format!("Link query failed: {error}")),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.form_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(Some(field)))) => {
                    let point = Vec2::new(
                        field.rect.origin.x + field.rect.size.width * 0.5,
                        field.rect.origin.y + field.rect.size.height * 0.5,
                    );
                    let page = self.form_page.unwrap_or(PageId(0));
                    self.begin_form_editor(page, point, field.value.clone());
                    self.form_field = Some(field);
                    ctx.request_repaint();
                }
                Ok(Some(Ok(None))) => {
                    self.form_field = None;
                }
                Ok(None) => self.form_rx = Some(rx),
                Ok(Some(Err(error))) => self.status = Some(format!("Form field query failed: {error}")),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.image_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(Some(raster)))) => result = Some(ObjectStatus::Image(std::sync::Arc::new(raster))),
                Ok(Some(Ok(None))) => self.status = Some("No image to extract".to_owned()),
                Ok(Some(Err(error))) => self.status = Some(format!("Image extraction failed: {error}")),
                Ok(None) => self.image_rx = Some(rx),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.paragraph_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(Some(paragraph)))) => {
                    self.status = Some(paragraph.text);
                    ctx.request_repaint();
                }
                Ok(None) => self.paragraph_rx = Some(rx),
                _ => {}
            }
        }
        if let Some(mut rx) = self.snapshot_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(snapshot))) => {
                    self.status = Some(format!("Undo: {}, redo: {}", snapshot.can_undo, snapshot.can_redo));
                }
                Ok(None) => self.snapshot_rx = Some(rx),
                _ => {}
            }
        }
        let mut pending = Vec::new();
        for mut poll in self.pending.drain(..) {
            match poll() {
                Some(Ok(())) => {
                    self.status = Some("Object updated".to_owned());
                    self.loaded_page = None;
                }
                Some(Err(error)) => self.status = Some(format!("Object update failed: {error}")),
                None => pending.push(poll),
            }
        }
        self.pending = pending;
        if let Some(action) = self.pending_action.take() {
            self.apply_action(actor, action);
        }
        let _ = actor;
        result
    }

    pub fn hit_test(&self, page: usize, point: Vec2) -> Option<(usize, &PageElement)> {
        self.elements
            .iter()
            .enumerate()
            .filter(|(_, element)| element.page.0 as usize == page)
            .find(|(_, element)| {
                point.x >= element.rect.origin.x
                    && point.x <= element.rect.origin.x + element.rect.size.width
                    && point.y >= element.rect.origin.y
                    && point.y <= element.rect.origin.y + element.rect.size.height
            })
    }

    pub fn select(&mut self, actor: &PdfiumActor, page: usize, point: Vec2) -> bool {
        let Some((index, element)) = self.hit_test(page, point) else {
            return false;
        };
        let kind = element.kind.clone();
        let rect = element.rect;
        let object_index = element.index;
        self.selected = Some((page, index));
        self.matrix = match &kind {
            PageElementKind::Image { matrix } | PageElementKind::Vector { matrix, .. } => Some(*matrix),
            PageElementKind::Paragraph(_paragraph) => {
                self.paragraph_rx = Some(actor.paragraph_at(PageId(page as u32), point));
                None
            }
            PageElementKind::Link { .. } => None,
        };
        self.pending_inspector = Some(match kind {
            PageElementKind::Paragraph(_) => crate::inspector::InspectorPanel::Text,
            PageElementKind::Image { .. } => crate::inspector::InspectorPanel::Image,
            PageElementKind::Vector { .. } => crate::inspector::InspectorPanel::Vector,
            PageElementKind::Link { .. } => crate::inspector::InspectorPanel::Link,
        });
        let _ = (object_index, rect);
        true
    }

    pub fn begin_drag(&mut self, page: usize, point: Vec2) {
        if let Some(matrix) = self.matrix {
            if let Some((selected_page, index)) = self.selected {
                if selected_page == page {
                    self.drag = Some((page, index, point, matrix));
                }
            }
        }
    }

    pub fn update_drag(&mut self, point: Vec2) {
        if let Some((_, _, start, matrix)) = self.drag {
            self.matrix = Some(arc_pdf_edit::translated(matrix, Vec2::new(point.x - start.x, point.y - start.y)));
        }
    }

    pub fn commit_drag(&mut self, actor: &PdfiumActor) {
        let Some((page, index, start, original)) = self.drag.take() else {
            return;
        };
        let Some(current) = self.matrix else {
            return;
        };
        let delta = Vec2::new(current.e - original.e, current.f - original.f);
        if delta.x.abs() < 0.5 && delta.y.abs() < 0.5 {
            let _ = start;
            return;
        }
        if let Some((_, element)) = self.hit_test(page, Vec2::new(original.e, original.f)) {
            if matches!(element.kind, PageElementKind::Vector { .. }) {
                self.push(actor.move_ink_annotation(PageId(page as u32), index, delta.x, delta.y));
                return;
            }
        }
        self.push(actor.set_object_matrix(PageId(page as u32), index, current));
    }

    pub fn form_field_at(&mut self, actor: &PdfiumActor, page: usize, point: Vec2) {
        self.form_page = Some(PageId(page as u32));
        self.form_rx = Some(actor.form_field_at(PageId(page as u32), point));
    }

    pub fn set_form_field(&mut self, actor: &PdfiumActor, page: usize, point: Vec2, value: String) {
        self.push(actor.set_form_field_value(PageId(page as u32), point, value));
        actor.reset_form_focus();
    }

    pub fn apply_action(&mut self, actor: &PdfiumActor, action: ObjectAction) {
        let Some((page, index)) = self.selected else {
            self.status = Some("Select an object first".to_owned());
            return;
        };
        match action {
            ObjectAction::RotateCw | ObjectAction::RotateCcw => {
                if let Some(matrix) = self.matrix {
                    self.push(actor.set_object_matrix(
                        PageId(page as u32),
                        index,
                        arc_pdf_edit::rotate(matrix, action == ObjectAction::RotateCw),
                    ));
                }
            }
            ObjectAction::FlipHorizontal | ObjectAction::FlipVertical => {
                if let Some(matrix) = self.matrix {
                    self.push(actor.set_object_matrix(
                        PageId(page as u32),
                        index,
                        arc_pdf_edit::flip(matrix, action == ObjectAction::FlipHorizontal),
                    ));
                }
            }
            ObjectAction::BringToFront | ObjectAction::BringForward | ObjectAction::SendBackward
            | ObjectAction::SendToBack => {
                let target = match action {
                    ObjectAction::BringToFront => self.elements.len().saturating_sub(1),
                    ObjectAction::BringForward => (index + 1).min(self.elements.len().saturating_sub(1)),
                    ObjectAction::SendBackward => index.saturating_sub(1),
                    _ => 0,
                };
                self.push(actor.reorder_object(PageId(page as u32), index, target));
            }
            ObjectAction::Delete => {
                let edit = arc_pdf_edit::ImageEdit {
                    page: PageId(page as u32),
                    path: std::path::PathBuf::new(),
                    rect: self
                        .elements
                        .get(index)
                        .map(|element| element.rect)
                        .unwrap_or_default(),
                    matrix: self.matrix.unwrap_or(arc_pdf_edit::matrix_for_rect(arc_pdf_model::Rect::new(0.0, 0.0, 1.0, 1.0))),
                };
                self.push(actor.remove_object(edit, index));
            }
            ObjectAction::ExtractImage => {
                self.image_rx = Some(actor.extract_image(PageId(page as u32), index));
            }
            ObjectAction::ReplaceImage => {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("Image", &["png", "jpg", "jpeg"])
                    .pick_file()
                else {
                    return;
                };
                let rect = self
                    .elements
                    .get(index)
                    .map(|element| element.rect)
                    .unwrap_or_default();
                let edit = arc_pdf_edit::ImageEdit {
                    page: PageId(page as u32),
                    path,
                    rect,
                    matrix: arc_pdf_edit::matrix_for_rect(rect),
                };
                self.push(actor.create_image(edit));
            }
            ObjectAction::DetachImage => {
                self.detach_image(actor, page, index);
            }
            ObjectAction::ReattachImage => {
                self.reattach_image(actor);
            }
            ObjectAction::ApplyLink => {
                let url = self.link_url().to_string();
                let mut rx = actor.annotation_state_at(PageId(page as u32), index);
                match rx.try_recv() {
                    Ok(Some(Ok(Some(mut state)))) => {
                        state.name = url;
                        self.push(actor.update_annotation(PageId(page as u32), index, state));
                    }
                    _ => self.status = Some("Link annotation not found".to_owned()),
                }
            }
        }
    }

    pub fn set_link_target(&mut self, url: String, page: usize) {
        self.link_url = url;
        self.link_page = page;
    }

    fn link_url(&self) -> &str {
        &self.link_url
    }

    pub fn create_text(&mut self, actor: &PdfiumActor, page: usize, point: Vec2) -> Option<(usize, arc_pdf_model::TextModel)> {
        let mut rx = actor.create_text(PageId(page as u32), point, 14.0);
        match rx.try_recv() {
            Ok(Some(Ok(value))) => Some(value),
            _ => None,
        }
    }

    pub fn request_snapshot(&mut self, actor: &PdfiumActor) {
        self.snapshot_rx = Some(actor.edit_snapshot());
    }

    pub fn detach_image(&mut self, actor: &PdfiumActor, page: usize, index: usize) {
        let mut rx = actor.detach_image(PageId(page as u32), index);
        match rx.try_recv() {
            Ok(Some(Ok(Some(token)))) => {
                self.detach_token = Some((page, index));
                self.detached_image_token = Some(token);
                self.status = Some(format!("Image detached ({token})"));
            }
            _ => self.status = Some("Image detach failed".to_owned()),
        }
    }

    pub fn reattach_image(&mut self, actor: &PdfiumActor) {
        let Some((page, index)) = self.detach_token.take() else {
            return;
        };
        if let Some(token) = self.image_token() {
            let _ = actor.reattach_image(PageId(page as u32), token, index);
            self.status = Some("Image reattached".to_owned());
        }
    }

    fn image_token(&self) -> Option<usize> {
        self.detached_image_token
    }

    pub fn form_field(&self) -> Option<&(PageId, Vec2, String)> {
        self.form_editor.as_ref()
    }

    pub fn begin_form_editor(&mut self, page: PageId, point: Vec2, value: String) {
        self.form_editor = Some((page, point, value));
    }

    pub fn cancel_form_editor(&mut self) {
        self.form_editor = None;
    }

    pub fn update_form_editor(&mut self, value: String) {
        if let Some((_, _, editor)) = self.form_editor.as_mut() {
            *editor = value;
        }
    }

    pub fn commit_form_editor(&mut self, actor: &PdfiumActor) {
        let Some((page, point, value)) = self.form_editor.take() else {
            return;
        };
        self.set_form_field(actor, page.0 as usize, point, value);
    }

    pub fn take_status(&mut self) -> Option<String> {
        self.status.take()
    }

    pub fn selected_rect(&self, page: usize) -> Option<Rect> {
        let (selected_page, index) = self.selected?;
        if selected_page != page {
            return None;
        }
        let rect = self.elements.get(index)?.rect;
        Some(Rect::from_min_size(
            Pos2::new(rect.origin.x, rect.origin.y),
            EguiVec2::new(rect.size.width, rect.size.height),
        ))
    }

    pub fn paint(&self, ui: &mut Ui, page: usize, page_rect: Rect, scale: f32) {
        let Some(rect) = self.selected_rect(page) else {
            return;
        };
        let rect = Rect::from_min_size(
            Pos2::new(page_rect.min.x + rect.min.x * scale, page_rect.min.y + rect.min.y * scale),
            rect.size() * scale,
        );
        ui.painter().rect_stroke(
            rect,
            2.0,
            egui::Stroke::new(1.0, Color32::from_rgb(0, 122, 255)),
            egui::StrokeKind::Outside,
        );
    }
}
