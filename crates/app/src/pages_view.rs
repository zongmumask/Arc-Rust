use egui::{Color32, Context, Pos2, Rect, TextureHandle, Ui, Vec2};
use futures::channel::oneshot;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::canvas::ReaderState;
use crate::navigation::NavigationState;
use crate::theme::{ACCENT, TOOLBAR_ICON_SIZE};
use arc_pdf_worker::{ActorError, DocumentInfo, PdfiumActor, PendingEditOutcome};

use crate::pending_edit::{CompletedEdit, EditId, EditRequest, EditValue, PendingEditQueue};

const COLUMNS: usize = 6;
const GAP: f32 = 20.0;
const INSET_X: f32 = 40.0;
const INSET_Y: f32 = 20.0;
const LABEL_H: f32 = 30.0;
const ASPECT: f32 = 1.414;

pub fn pages_background(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(0x1C, 0x1C, 0x1E)
    } else {
        Color32::from_rgb(0xF7, 0xF7, 0xF7)
    }
}
const FLIGHT_DURATION: Duration = Duration::from_millis(300);
const CROSSFADE_DURATION: Duration = Duration::from_millis(80);
const REFLOW_TAU: f32 = 0.045; // ~130ms for other pages to slide into place
const DROP_DURATION: Duration = Duration::from_millis(260);
const LIFT_SCALE: f32 = 1.04;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Show,
    Dismiss,
}

struct Flight {
    page: usize,
    texture: TextureHandle,
    from: Rect,
    to: Rect,
}

enum DragPhase {
    Dragging,
    Dropping {
        started: Instant,
        from: Rect,
        to: Rect,
        texture: Option<TextureHandle>,
    },
}

struct DragState {
    page: usize,
    target: usize,
    pointer: Pos2,
    /// Animated grid cell (col, row) for each page while the grid reflows.
    cells: Vec<Vec2>,
    /// Frozen preview order so an async document reload cannot shift the grid
    /// while the drop flight is still landing.
    order: Vec<usize>,
    last_tick: Instant,
    phase: DragPhase,
}

#[derive(Clone, Debug)]
enum PageTaskKind {
    Reload {
        select: Option<usize>,
        reorder: Option<(usize, usize)>,
    },
    Copy {
        count: usize,
    },
    Extract {
        path: PathBuf,
    },
    Mutate,
}

enum PageTaskResult {
    Ok,
    Failed,
    Select(usize),
    Partial { applied: usize, failed: usize },
    Info(DocumentInfo),
    Bytes(Vec<u8>),
}

#[derive(Clone, Copy)]
enum EditTaskMode {
    Unit,
    Bool,
    Select(usize),
    Batch,
}

struct PageTask {
    kind: PageTaskKind,
    edit_ids: Vec<EditId>,
    edit_mode: EditTaskMode,
    poll: Option<Box<dyn FnMut() -> Option<PageTaskResult> + Send>>,
}

impl PageTask {
    fn edit(ids: Vec<EditId>, kind: PageTaskKind, mode: EditTaskMode) -> Self {
        Self {
            kind,
            edit_ids: ids,
            edit_mode: mode,
            poll: None,
        }
    }

    fn info(
        mut rx: oneshot::Receiver<Result<DocumentInfo, ActorError>>,
        select: Option<usize>,
        reorder: Option<(usize, usize)>,
    ) -> Self {
        Self {
            kind: PageTaskKind::Reload { select, reorder },
            edit_ids: Vec::new(),
            edit_mode: EditTaskMode::Unit,
            poll: Some(Box::new(move || match rx.try_recv() {
                Ok(Some(Ok(info))) => Some(PageTaskResult::Info(info)),
                Ok(None) => None,
                _ => Some(PageTaskResult::Failed),
            })),
        }
    }

    fn bytes(
        mut rx: oneshot::Receiver<Result<Vec<u8>, ActorError>>,
        kind: PageTaskKind,
    ) -> Self {
        Self {
            kind,
            edit_ids: Vec::new(),
            edit_mode: EditTaskMode::Unit,
            poll: Some(Box::new(move || match rx.try_recv() {
                Ok(Some(Ok(bytes))) => Some(PageTaskResult::Bytes(bytes)),
                Ok(None) => None,
                _ => Some(PageTaskResult::Failed),
            })),
        }
    }

    fn resolve_edits(&self, completions: &[CompletedEdit]) -> Option<PageTaskResult> {
        let mut changed = 0usize;
        let mut failed = 0usize;
        let mut changed_bool_true = false;
        for id in &self.edit_ids {
            let completion = completions.iter().find(|edit| edit.edit_id == *id)?;
            match &completion.outcome {
                PendingEditOutcome::Changed { .. } => {
                    changed += 1;
                    if matches!(&completion.value, EditValue::Bool(true)) {
                        changed_bool_true = true;
                    }
                }
                PendingEditOutcome::Unchanged { .. } => {}
                PendingEditOutcome::Failed { .. } => failed += 1,
            }
        }
        Some(match self.edit_mode {
            EditTaskMode::Unit => {
                if failed == 0 && changed > 0 {
                    PageTaskResult::Ok
                } else {
                    PageTaskResult::Failed
                }
            }
            EditTaskMode::Bool => {
                if changed_bool_true {
                    PageTaskResult::Ok
                } else {
                    PageTaskResult::Failed
                }
            }
            EditTaskMode::Select(page) => {
                if failed == 0 && changed > 0 {
                    PageTaskResult::Select(page)
                } else {
                    PageTaskResult::Failed
                }
            }
            EditTaskMode::Batch => {
                if failed == 0 && changed > 0 {
                    PageTaskResult::Ok
                } else if changed > 0 {
                    PageTaskResult::Partial { applied: changed, failed }
                } else {
                    PageTaskResult::Failed
                }
            }
        })
    }
}

pub struct PageUiOutput {
    pub exit: bool,
    pub drag_commit: Option<(usize, usize)>,
}

pub struct PagesViewState {
    active: bool,
    scroll_offset: f32,
    transition: Option<(Kind, Instant, Vec<Flight>)>,
    token: u64,
    pending_dismiss: bool,
    shown: bool,
    reader_sources: Vec<(usize, TextureHandle, Rect)>,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    drag: Option<DragState>,
    clipboard: Option<(Vec<u8>, usize)>,
    error: Option<String>,
    tasks: Vec<PageTask>,
    pending_reorder: Option<(usize, usize)>,
}

impl Default for PagesViewState {
    fn default() -> Self {
        Self {
            active: false,
            scroll_offset: 0.0,
            transition: None,
            token: 0,
            pending_dismiss: false,
            shown: false,
            reader_sources: Vec::new(),
            selected: BTreeSet::new(),
            anchor: None,
            drag: None,
            clipboard: None,
            error: None,
            tasks: Vec::new(),
            pending_reorder: None,
        }
    }
}

impl PagesViewState {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn dismissing(&self) -> bool {
        self.pending_dismiss || matches!(self.transition, Some((Kind::Dismiss, _, _)))
    }

    /// Opacity of the reader destination while a dismiss flight is in progress.
    /// The reader stays blank until the flying pages land, symmetrically to how
    /// fly-in destination slots stay empty until the flight arrives.
    pub fn dismiss_reader_opacity(&self) -> f32 {
        match self.transition.as_ref() {
            Some((Kind::Dismiss, started, flights)) if !flights.is_empty() => {
                flight_landing_factor(started.elapsed(), true)
            }
            _ => 1.0,
        }
    }

    pub fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    pub fn overlay_opacity(&self) -> f32 {
        let Some((kind, started, flights)) = self.transition.as_ref() else {
            return 1.0;
        };
        let duration = if flights.is_empty() {
            0.15
        } else {
            FLIGHT_DURATION.as_secs_f32() + CROSSFADE_DURATION.as_secs_f32()
        };
        let t = (started.elapsed().as_secs_f32() / duration).clamp(0.0, 1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        match kind {
            Kind::Show => eased,
            Kind::Dismiss => 1.0 - eased,
        }
    }

    pub fn request_show(&mut self) {
        if !self.active && !self.pending_dismiss {
            self.active = true;
        }
    }

    pub fn request_dismiss(&mut self) {
        if self.active {
            self.pending_dismiss = true;
        }
    }

    pub fn needs_show(&self) -> bool {
        self.active && !self.shown && !self.pending_dismiss && self.transition.is_none()
    }

    pub fn needs_dismiss(&self) -> bool {
        self.pending_dismiss && self.transition.is_none()
    }

    pub fn center_grid_on(&mut self, current_page: usize, rect: Rect, page_count: usize) {
        if page_count == 0 {
            self.scroll_offset = 0.0;
            return;
        }
        let (_, item_height) = grid_metrics(rect.width());
        let row = current_page.min(page_count - 1) / COLUMNS;
        let row_top = INSET_Y + row as f32 * (item_height + GAP);
        let viewport = rect.height().max(1.0);
        let max_offset = (grid_height(rect.width(), page_count) - viewport).max(0.0);
        self.scroll_offset = (row_top + item_height * 0.5 - viewport * 0.5).clamp(0.0, max_offset);
    }

    pub fn begin_show(
        &mut self,
        ctx: &Context,
        sources: Vec<(usize, TextureHandle, Rect)>,
        rect: Rect,
        page_count: usize,
        thumbnails: impl Fn(usize) -> Option<TextureHandle>,
    ) {
        self.active = true;
        self.shown = false;
        self.error = None;
        self.drag = None;
        self.reader_sources = sources.clone();
        self.token = self.token.wrapping_add(1);
        let flights = self.build_flights(Kind::Show, sources, rect, page_count, thumbnails);
        self.transition = Some((Kind::Show, Instant::now(), flights));
        ctx.request_repaint();
    }

    pub fn begin_dismiss(
        &mut self,
        ctx: &Context,
        sources: Vec<(usize, TextureHandle, Rect)>,
        rect: Rect,
        page_count: usize,
        thumbnails: impl Fn(usize) -> Option<TextureHandle>,
    ) {
        self.token = self.token.wrapping_add(1);
        self.drag = None;
        let sources = if sources.is_empty() {
            self.reader_sources.clone()
        } else {
            sources
        };
        let flights = self.build_flights(Kind::Dismiss, sources, rect, page_count, thumbnails);
        self.transition = Some((Kind::Dismiss, Instant::now(), flights));
        ctx.request_repaint();
    }

    fn build_flights(
        &self,
        kind: Kind,
        sources: Vec<(usize, TextureHandle, Rect)>,
        rect: Rect,
        page_count: usize,
        thumbnails: impl Fn(usize) -> Option<TextureHandle>,
    ) -> Vec<Flight> {
        let mut flights: Vec<Flight> = sources
            .into_iter()
            .filter_map(|(page, texture, from)| {
                let to = thumbnail_rect(page, rect, self.scroll_offset, page_count)?;
                let (from, to) = match kind {
                    Kind::Show => (from, to),
                    Kind::Dismiss => (to, from),
                };
                Some(Flight {
                    page,
                    texture,
                    from,
                    to,
                })
            })
            .collect();
        if flights.is_empty() {
            for page in 0..page_count.min(12) {
                let Some(texture) = thumbnails(page) else {
                    continue;
                };
                let Some(to) = thumbnail_rect(page, rect, self.scroll_offset, page_count) else {
                    continue;
                };
                let from = to;
                flights.push(Flight {
                    page,
                    texture,
                    from,
                    to,
                });
            }
        }
        flights
    }

    pub fn poll(&mut self, ctx: &Context) {
        let Some((kind, started, flights)) = self.transition.as_ref() else {
            return;
        };
        let elapsed = started.elapsed();
        let duration = if flights.is_empty() {
            Duration::from_millis(150)
        } else {
            FLIGHT_DURATION + CROSSFADE_DURATION
        };
        if elapsed < duration {
            ctx.request_repaint();
            return;
        }
        if *kind == Kind::Dismiss {
            self.active = false;
            self.pending_dismiss = false;
            self.shown = false;
        } else {
            self.shown = true;
        }
        self.transition = None;
    }

    pub fn selected_indices(&self) -> Vec<usize> {
        self.selected.iter().copied().collect()
    }

    pub fn has_clipboard(&self) -> bool {
        self.clipboard
            .as_ref()
            .is_some_and(|(bytes, count)| !bytes.is_empty() && *count > 0)
    }

    fn select_single(&mut self, page: usize) {
        self.selected.clear();
        self.selected.insert(page);
        self.anchor = Some(page);
    }

    fn select_range(&mut self, anchor: usize, page: usize) {
        self.selected.clear();
        let (start, end) = if anchor <= page {
            (anchor, page)
        } else {
            (page, anchor)
        };
        for index in start..=end {
            self.selected.insert(index);
        }
    }

    fn toggle(&mut self, page: usize) {
        if !self.selected.remove(&page) {
            self.selected.insert(page);
        }
        self.anchor = Some(page);
    }

    fn clamp_selection(&mut self, page_count: usize) {
        self.selected.retain(|page| *page < page_count);
        if let Some(anchor) = self.anchor {
            if anchor >= page_count {
                self.anchor = self.selected.iter().next_back().copied();
            }
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.page >= page_count || drag.target >= page_count)
        {
            self.drag = None;
        }
    }

    pub fn action_anchor(&self, page_count: usize) -> usize {
        self.selected
            .iter()
            .next_back()
            .copied()
            .or_else(|| self.selected.iter().next().copied())
            .unwrap_or(page_count.saturating_sub(1))
            .min(page_count.saturating_sub(1))
    }

    pub fn insert_page(
        &mut self,
        queue: &mut PendingEditQueue,
        page_count: usize,
        size: arc_pdf_model::Size,
    ) {
        let anchor = self.action_anchor(page_count);
        let id = queue.enqueue(EditRequest::InsertBlankPage {
            index: anchor + 1,
            width: size.width,
            height: size.height,
        });
        self.tasks.push(PageTask::edit(
            vec![id],
            PageTaskKind::Mutate,
            EditTaskMode::Select(anchor + 1),
        ));
    }

    pub fn append_file(&mut self, queue: &mut PendingEditQueue, page_count: usize) -> Option<String> {
        let path = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .pick_file()?;
        let anchor = self.action_anchor(page_count);
        let id = queue.enqueue(EditRequest::AppendPages {
            path,
            index: anchor + 1,
        });
        self.tasks
            .push(PageTask::edit(vec![id], PageTaskKind::Mutate, EditTaskMode::Unit));
        Some("Appending pages…".to_owned())
    }

    pub fn rotate_selected(&mut self, queue: &mut PendingEditQueue) {
        let indices = self.selected_indices();
        if indices.is_empty() {
            return;
        }
        let ids = queue.enqueue_batch(
            indices
                .into_iter()
                .map(EditRequest::RotatePage)
                .collect(),
        );
        self.tasks
            .push(PageTask::edit(ids, PageTaskKind::Mutate, EditTaskMode::Batch));
    }

    pub fn copy_selected(&mut self, actor: &PdfiumActor) {
        let indices = self.selected_indices();
        if indices.is_empty() {
            return;
        }
        let count = indices.len();
        let rx = actor.export_pages(indices);
        self.tasks
            .push(PageTask::bytes(rx, PageTaskKind::Copy { count }));
    }

    pub fn paste_after_anchor(&mut self, queue: &mut PendingEditQueue, page_count: usize) {
        let Some((data, count)) = self.clipboard.clone() else {
            return;
        };
        let anchor = self.action_anchor(page_count);
        let id = queue.enqueue(EditRequest::InsertPagesFromBytes {
            data,
            index: anchor + 1,
            expected_count: count,
        });
        self.tasks
            .push(PageTask::edit(vec![id], PageTaskKind::Mutate, EditTaskMode::Unit));
    }

    pub fn extract_selected(&mut self, actor: &PdfiumActor) {
        let indices = self.selected_indices();
        if indices.is_empty() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("pages.pdf")
            .save_file()
        else {
            return;
        };
        let rx = actor.export_pages(indices);
        self.tasks
            .push(PageTask::bytes(rx, PageTaskKind::Extract { path }));
    }

    pub fn delete_selected(&mut self, queue: &mut PendingEditQueue, page_count: usize) {
        let indices = self.selected_indices();
        if indices.is_empty() {
            return;
        }
        if indices.len() >= page_count {
            self.error = Some("Cannot delete all pages".to_owned());
            return;
        }
        let ids = queue.enqueue_batch(
            indices
                .into_iter()
                .rev()
                .map(EditRequest::DeletePage)
                .collect(),
        );
        self.tasks
            .push(PageTask::edit(ids, PageTaskKind::Mutate, EditTaskMode::Batch));
    }

    pub fn commit_move(&mut self, queue: &mut PendingEditQueue, from: usize, to: usize) {
        if from == to {
            return;
        }
        let id = queue.enqueue(EditRequest::MovePage { from, to });
        self.tasks
            .push(PageTask::edit(vec![id], PageTaskKind::Mutate, EditTaskMode::Bool));
        self.pending_reorder = Some((from, to));
    }

    pub fn poll_tasks(
        &mut self,
        ctx: &Context,
        actor: &PdfiumActor,
        reader: &mut Option<ReaderState>,
        nav: &mut NavigationState,
        completions: &[CompletedEdit],
    ) -> Option<String> {
        let mut remaining = Vec::new();
        let mut status = None;
        for mut task in std::mem::take(&mut self.tasks) {
            let polled = if task.edit_ids.is_empty() {
                task.poll.as_mut().and_then(|poll| poll())
            } else {
                task.resolve_edits(completions)
            };
            match polled {
                None => remaining.push(task),
                Some(result) => match (task.kind, result) {
                    (
                        PageTaskKind::Reload { select, reorder },
                        PageTaskResult::Info(info),
                    ) => {
                        let generation = info.generation.0;
                        let page_count = info.page_sizes.len();
                        let page_sizes = info.page_sizes.clone();
                        if let Some(reader) = reader.as_mut() {
                            reader.reload_document(info, actor);
                        }
                        if let Some((from, to)) = reorder {
                            nav.reload_after_page_move(page_count, page_sizes, generation, from, to);
                        } else {
                            nav.set_document(page_count, page_sizes, generation);
                        }
                        self.clamp_selection(page_count);
                        if let Some(page) = select {
                            self.select_single(page.min(page_count.saturating_sub(1)));
                        }
                        self.error = None;
                        status = Some("Pages updated".to_owned());
                    }
                    (PageTaskKind::Copy { count }, PageTaskResult::Bytes(bytes)) => {
                        self.clipboard = Some((bytes, count));
                        self.error = None;
                        status = Some(format!("Copied {count} page(s)"));
                    }
                    (PageTaskKind::Extract { path }, PageTaskResult::Bytes(bytes)) => {
                        match std::fs::write(&path, bytes) {
                            Ok(()) => {
                                self.error = None;
                                status = Some(format!("Extracted to {}", path.display()));
                            }
                            Err(error) => {
                                self.error = Some(error.to_string());
                                status = Some("Extract failed".to_owned());
                            }
                        }
                    }
                    (_, PageTaskResult::Select(page)) => {
                        let reorder = self.pending_reorder.take();
                        remaining.push(PageTask::info(actor.metadata(), Some(page), reorder));
                    }
                    (PageTaskKind::Mutate, PageTaskResult::Ok) => {
                        let reorder = self.pending_reorder.take();
                        remaining.push(PageTask::info(
                            actor.metadata(),
                            reorder.map(|(_, to)| to),
                            reorder,
                        ));
                    }
                    (
                        PageTaskKind::Mutate,
                        PageTaskResult::Partial { applied, failed },
                    ) => {
                        let message =
                            format!("Page operation partially applied: {applied} applied, {failed} failed");
                        self.error = Some(message.clone());
                        status = Some(message);
                        let reorder = self.pending_reorder.take();
                        remaining.push(PageTask::info(actor.metadata(), None, reorder));
                    }
                    (_, PageTaskResult::Failed) => {
                        self.pending_reorder = None;
                        self.error = Some("Page operation failed".to_owned());
                        status = Some("Page operation failed".to_owned());
                    }
                    _ => {
                        self.pending_reorder = None;
                        self.error = Some("Page operation failed".to_owned());
                    }
                },
            }
        }
        self.tasks = remaining;
        if !self.tasks.is_empty() {
            ctx.request_repaint();
        }
        status
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        page_count: usize,
        thumbnails: impl Fn(usize) -> Option<TextureHandle>,
    ) -> PageUiOutput {
        let dark = ui.visuals().dark_mode;
        let mut painter = ui.painter().clone();
        // Keep scrolled thumbnails, labels and shadows inside the grid rect so
        // they never paint over the titlebar. The floating toolbar is painted
        // afterwards, on top of the grid. Flight animations still use
        // `ui.painter()` unclipped by `rect`.
        painter.shrink_clip_rect(rect);
        painter.set_opacity(self.overlay_opacity());
        // Only the destination slots of flying pages stay empty during fly-in;
        // all other slots show their content immediately. Fly-out hides every
        // slot (placeholder and thumbnail) right away so only the flying pages
        // carry content.
        let (show_flight, dismiss_flight, flight_pages, landing) = match self.transition.as_ref() {
            Some((kind, started, flights)) => (
                *kind == Kind::Show && !flights.is_empty(),
                *kind == Kind::Dismiss,
                flights.iter().map(|flight| flight.page).collect::<Vec<_>>(),
                flight_landing_factor(started.elapsed(), !flights.is_empty()),
            ),
            None => (false, false, Vec::new(), 1.0),
        };
        let text_color = if dark {
            Color32::from_rgb(0xF5, 0xF5, 0xF7)
        } else {
            Color32::from_rgb(0x1D, 0x1D, 0x1F)
        };
        let muted = if dark {
            Color32::from_rgb(0x98, 0x98, 0x9D)
        } else {
            Color32::from_rgb(0x6E, 0x6E, 0x73)
        };

        let output = crate::scrollbar::ArcScrollArea::vertical()
            .id_salt("pages_grid")
            .auto_shrink([false, true])
            .vertical_scroll_offset(self.scroll_offset)
            .show_output(ui, |ui| {
                ui.add_space(grid_height(rect.width(), page_count));
            });
        self.scroll_offset = output.state.clamped_offset().y;

        let (item_width, _) = grid_metrics(rect.width());
        let placeholder_fill = if dark {
            Color32::from_rgb(0x2C, 0x2C, 0x2E)
        } else {
            Color32::WHITE
        };
        let mut drag_commit = None;
        let mut drag_started_this_frame = false;

        // Finish a drop flight once the floating page has reached its slot, and
        // advance the smooth reflow of all non-dragged pages.
        if let Some(drag) = self.drag.as_ref() {
            if let DragPhase::Dropping { started, .. } = drag.phase {
                if started.elapsed() >= DROP_DURATION {
                    self.drag = None;
                }
            }
        }
        let mut reflow_moving = false;
        if let Some(drag) = self.drag.as_mut() {
            let now = Instant::now();
            let dt = (now - drag.last_tick).as_secs_f32().clamp(0.0, 0.05);
            drag.last_tick = now;
            for (slot, page) in drag.order.iter().enumerate() {
                if slot == drag.target || *page == drag.page {
                    continue;
                }
                if let Some(cell) = drag.cells.get_mut(*page) {
                    let target_cell = grid_cell(slot);
                    *cell = reflow_step(*cell, target_cell, dt);
                    if *cell != target_cell {
                        reflow_moving = true;
                    }
                }
            }
            if reflow_moving || matches!(drag.phase, DragPhase::Dropping { .. }) {
                ui.ctx().request_repaint();
            }
        }

        let slot_pages: Vec<Option<usize>> = match self.drag.as_ref() {
            Some(drag) => {
                let mut slots = vec![None; page_count];
                let mut pages = drag
                    .order
                    .iter()
                    .copied()
                    .filter(|&page| page != drag.page);
                for (slot, entry) in slots.iter_mut().enumerate() {
                    if slot == drag.target {
                        continue; // completely blank hole for the dragged page
                    }
                    *entry = pages.next();
                }
                slots
            }
            None => (0..page_count).map(Some).collect(),
        };

        for (slot, page_opt) in slot_pages.iter().enumerate() {
            let Some(page) = *page_opt else {
                continue;
            };
            let thumb_rect = match self.drag.as_ref() {
                Some(drag) => slot_rect_at_cell(
                    drag.cells.get(page).copied().unwrap_or_else(|| grid_cell(slot)),
                    rect,
                    self.scroll_offset,
                ),
                None => slot_rect(slot, rect, self.scroll_offset),
            };
            let label_rect = Rect::from_min_size(
                Pos2::new(thumb_rect.min.x, thumb_rect.max.y),
                Vec2::new(item_width, LABEL_H),
            );
            let hit_rect = thumb_rect.union(label_rect).intersect(rect);
            if !rect.intersects(hit_rect) {
                continue;
            }
            let response = ui.interact(
                hit_rect,
                ui.make_persistent_id(("pages-page", page)),
                egui::Sense::click_and_drag(),
            );
            if response.clicked() {
                let modifiers = ui.input(|input| input.modifiers);
                if modifiers.command || modifiers.ctrl || modifiers.alt {
                    self.toggle(page);
                } else if modifiers.shift {
                    let anchor = self.anchor.unwrap_or(page);
                    self.select_range(anchor, page);
                } else {
                    self.select_single(page);
                }
            }
            if response.drag_started() && self.drag.is_none() {
                let pointer = ui
                    .input(|input| input.pointer.interact_pos())
                    .unwrap_or(thumb_rect.center());
                self.drag = Some(DragState::new(page, pointer, page_count));
                drag_started_this_frame = true;
                ui.ctx().request_repaint();
                continue; // lifted out of the slot on the first drag frame
            }

            let selected = self.selected.contains(&page);
            let mut slot_painter = painter.clone();
            let slot_opacity = if dismiss_flight {
                // No placeholder background, shadow or label during fly-out.
                0.0
            } else if show_flight && flight_pages.contains(&page) {
                // No placeholder background or shadow at the flight's target
                // until the flying page lands.
                self.overlay_opacity() * landing
            } else {
                self.overlay_opacity()
            };
            slot_painter.set_opacity(slot_opacity);
            let shadow = small_shadow();
            let shadow_radius = (4.0 - shadow.blur as f32 * 0.5).max(0.0);
            slot_painter.add(shadow.as_shape(thumb_rect, shadow_radius));
            slot_painter.rect_filled(thumb_rect, 4.0, placeholder_fill);
            if let Some(texture) = thumbnails(page) {
                let fit = (thumb_rect.width() / texture.resolution_vec2().x.max(1.0))
                    .min(thumb_rect.height() / texture.resolution_vec2().y.max(1.0))
                    .min(1.0);
                let image_rect = Rect::from_center_size(
                    thumb_rect.center(),
                    texture.resolution_vec2() * fit,
                );
                slot_painter.image(
                    texture.id(),
                    image_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            if selected {
                slot_painter.rect_stroke(
                    thumb_rect.shrink(1.5),
                    4.0,
                    egui::Stroke::new(3.0, ACCENT),
                    egui::StrokeKind::Middle,
                );
            }
            slot_painter.text(
                Pos2::new(thumb_rect.center().x, thumb_rect.max.y + 15.0),
                egui::Align2::CENTER_CENTER,
                format!("{}", page + 1),
                egui::FontId::proportional(13.0),
                if selected { text_color } else { muted },
            );
        }

        // Keep the drag gesture registered on the lifted page so egui reports
        // `dragged` / `drag_stopped` even after the page leaves its slot.
        if !drag_started_this_frame {
            if let Some(drag) = self.drag.as_ref() {
                let dragging = matches!(drag.phase, DragPhase::Dragging);
                let drag_rect = drag
                    .floating_rect(rect, self.scroll_offset)
                    .intersect(rect);
                let drag_id = ui.make_persistent_id(("pages-page", drag.page));
                let response = ui.interact(drag_rect, drag_id, egui::Sense::click_and_drag());
                if dragging && (response.dragged() || response.drag_stopped()) {
                    if let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
                        let target =
                            slot_from_pointer(pointer, rect, self.scroll_offset, page_count);
                        if let Some(drag) = self.drag.as_mut() {
                            if drag.target != target {
                                drag.target = target;
                                drag.order = drag.preview_order(page_count);
                            }
                            drag.pointer = pointer;
                        }
                    }
                }
                if dragging && response.drag_stopped() {
                    if let Some(drag) = self.drag.as_mut() {
                        let from = lifted_rect(drag.pointer, rect, self.scroll_offset);
                        let to = slot_rect(drag.target, rect, self.scroll_offset);
                        drag.phase = DragPhase::Dropping {
                            started: Instant::now(),
                            from,
                            to,
                            texture: thumbnails(drag.page),
                        };
                        if drag.page != drag.target {
                            drag_commit = Some((drag.page, drag.target));
                        }
                    }
                    ui.ctx().request_repaint();
                }
            }
        }

        let mut exit = false;
        let exit_rect = Rect::from_min_size(
            Pos2::new(rect.max.x - 12.0 - TOOLBAR_ICON_SIZE, rect.min.y + 12.0),
            Vec2::splat(TOOLBAR_ICON_SIZE),
        );
        if ui
            .interact(exit_rect, ui.make_persistent_id("pages-exit"), egui::Sense::click())
            .clicked()
        {
            exit = true;
        }
        painter.text(
            exit_rect.center(),
            egui::Align2::CENTER_CENTER,
            "✕",
            egui::FontId::proportional(18.0),
            text_color,
        );
        if let Some(error) = &self.error {
            let text = egui::WidgetText::from(error.as_str())
                .color(Color32::from_rgb(0xFF, 0x6B, 0x6B))
                .into_galley(ui, None, rect.width() - 24.0, egui::FontId::proportional(12.0));
            let banner = Rect::from_min_size(
                Pos2::new(rect.center().x - text.size().x * 0.5 - 10.0, rect.min.y + 60.0),
                Vec2::new(text.size().x + 20.0, 28.0),
            );
            painter.rect_filled(
                banner,
                6.0,
                if dark {
                    Color32::from_rgb(0x3A, 0x1E, 0x1E)
                } else {
                    Color32::from_rgb(0xFD, 0xEC, 0xEC)
                },
            );
            painter.galley(banner.min + Vec2::new(10.0, 5.0), text, text_color);
        }
        // Draw the lifted page above the grid and the empty hole, then fly it
        // into the hole on release.
        if let Some(drag) = self.drag.as_ref() {
            let float_rect = drag.floating_rect(rect, self.scroll_offset);
            let float_shadow = egui::Shadow {
                offset: [0, 8],
                blur: 24,
                spread: 0,
                color: Color32::from_black_alpha(72),
            };
            painter.add(float_shadow.as_shape(float_rect, 6.0));
            painter.rect_filled(float_rect, 6.0, placeholder_fill);
            let texture = match &drag.phase {
                DragPhase::Dropping { texture, .. } => texture.clone(),
                DragPhase::Dragging => thumbnails(drag.page),
            };
            if let Some(texture) = texture {
                let fit = (float_rect.width() / texture.resolution_vec2().x.max(1.0))
                    .min(float_rect.height() / texture.resolution_vec2().y.max(1.0))
                    .min(1.0);
                let image_rect = Rect::from_center_size(
                    float_rect.center(),
                    texture.resolution_vec2() * fit,
                );
                painter.image(
                    texture.id(),
                    image_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        self.paint_flights(ui.painter());
        PageUiOutput { exit, drag_commit }
    }


    fn paint_flights(&self, painter: &egui::Painter) {
        let Some((_, started, flights)) = self.transition.as_ref() else {
            return;
        };
        if flights.is_empty() {
            return;
        }
        let t = (started.elapsed().as_secs_f32() / FLIGHT_DURATION.as_secs_f32()).clamp(0.0, 1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        let fade = 1.0 - ((t - 0.78) / 0.22).clamp(0.0, 1.0);
        for flight in flights {
            let rect = Rect::from_min_max(
                Pos2::new(
                    flight.from.min.x + (flight.to.min.x - flight.from.min.x) * eased,
                    flight.from.min.y + (flight.to.min.y - flight.from.min.y) * eased,
                ),
                Pos2::new(
                    flight.from.max.x + (flight.to.max.x - flight.from.max.x) * eased,
                    flight.from.max.y + (flight.to.max.y - flight.from.max.y) * eased,
                ),
            );
            painter.image(
                flight.texture.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::from_white_alpha((fade * 255.0) as u8),
            );
        }
    }
}

fn small_shadow() -> egui::Shadow {
    egui::Shadow {
        offset: [0, 0],
        blur: 10,
        spread: 0,
        color: Color32::from_black_alpha(38),
    }
}

pub fn visible_page_range(rect: Rect, scroll_y: f32, page_count: usize) -> std::ops::Range<usize> {
    let (_, item_height) = grid_metrics(rect.width());
    let stride = item_height + GAP;
    let first_row = (scroll_y / stride).floor().max(0.0) as usize;
    let rows = (rect.height() / stride).ceil() as usize + 2;
    (first_row * COLUMNS).min(page_count)..((first_row + rows) * COLUMNS).min(page_count)
}

/// Relative opacity of a flight's destination (a fly-in grid slot or the
/// fly-out reader). It stays completely invisible while the flight travels,
/// then appears as the flight fades out at landing.
fn flight_landing_factor(elapsed: Duration, has_flights: bool) -> f32 {
    if !has_flights {
        return 1.0;
    }
    let t = (elapsed.as_secs_f32() / FLIGHT_DURATION.as_secs_f32()).clamp(0.0, 1.0);
    let flight_fade = 1.0 - ((t - 0.78) / 0.22).clamp(0.0, 1.0);
    let crossfade = (elapsed.saturating_sub(FLIGHT_DURATION).as_secs_f32()
        / CROSSFADE_DURATION.as_secs_f32())
    .clamp(0.0, 1.0);
    (1.0 - flight_fade).max(crossfade)
}

fn grid_metrics(width: f32) -> (f32, f32) {
    let inner = (width - INSET_X * 2.0 - GAP * (COLUMNS as f32 - 1.0)).max(120.0);
    let item_width = inner / COLUMNS as f32;
    (item_width, item_width * ASPECT + LABEL_H)
}

fn grid_height(width: f32, page_count: usize) -> f32 {
    let (_, item_height) = grid_metrics(width);
    let rows = page_count.div_ceil(COLUMNS);
    INSET_Y * 2.0 + rows as f32 * (item_height + GAP)
}

impl DragState {
    fn new(page: usize, pointer: Pos2, page_count: usize) -> Self {
        let mut drag = Self {
            page,
            target: page,
            pointer,
            cells: (0..page_count).map(grid_cell).collect(),
            order: Vec::new(),
            last_tick: Instant::now(),
            phase: DragPhase::Dragging,
        };
        drag.order = drag.preview_order(page_count);
        drag
    }

    /// Reordered page indices with the dragged page inserted at `target`.
    fn preview_order(&self, page_count: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..page_count).collect();
        if self.page < order.len() && self.target < order.len() {
            let page = order.remove(self.page);
            order.insert(self.target, page);
        }
        order
    }

    /// Rect of the lifted page: follows the pointer while dragging and flies
    /// into the target slot on release.
    fn floating_rect(&self, rect: Rect, scroll_y: f32) -> Rect {
        match self.phase {
            DragPhase::Dragging => lifted_rect(self.pointer, rect, scroll_y),
            DragPhase::Dropping { started, from, to, .. } => {
                let t = (started.elapsed().as_secs_f32() / DROP_DURATION.as_secs_f32())
                    .clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                Rect::from_min_max(
                    Pos2::new(
                        from.min.x + (to.min.x - from.min.x) * eased,
                        from.min.y + (to.min.y - from.min.y) * eased,
                    ),
                    Pos2::new(
                        from.max.x + (to.max.x - from.max.x) * eased,
                        from.max.y + (to.max.y - from.max.y) * eased,
                    ),
                )
            }
        }
    }
}

fn grid_cell(slot: usize) -> Vec2 {
    Vec2::new((slot % COLUMNS) as f32, (slot / COLUMNS) as f32)
}

fn slot_rect_at_cell(cell: Vec2, rect: Rect, scroll_y: f32) -> Rect {
    let (item_width, item_height) = grid_metrics(rect.width());
    Rect::from_min_size(
        Pos2::new(
            rect.min.x + INSET_X + cell.x * (item_width + GAP),
            rect.min.y + INSET_Y + cell.y * (item_height + GAP) - scroll_y,
        ),
        Vec2::new(item_width, item_width * ASPECT),
    )
}

fn slot_rect(slot: usize, rect: Rect, scroll_y: f32) -> Rect {
    slot_rect_at_cell(grid_cell(slot), rect, scroll_y)
}

fn lifted_rect(pointer: Pos2, rect: Rect, scroll_y: f32) -> Rect {
    Rect::from_center_size(pointer, slot_rect(0, rect, scroll_y).size() * LIFT_SCALE)
}

fn slot_from_pointer(pointer: Pos2, rect: Rect, scroll_y: f32, page_count: usize) -> usize {
    let (item_width, item_height) = grid_metrics(rect.width());
    let x = (pointer.x - rect.min.x) - INSET_X;
    let y = (pointer.y - rect.min.y + scroll_y) - INSET_Y;
    let col = (x / (item_width + GAP)).floor().max(0.0) as usize;
    let row = (y / (item_height + GAP)).floor().max(0.0) as usize;
    (row * COLUMNS + col).min(page_count.saturating_sub(1))
}

/// Frame-rate-independent step toward a page's target grid cell, snapping once
/// close enough so the reflow settles cleanly.
fn reflow_step(current: Vec2, target: Vec2, dt: f32) -> Vec2 {
    let factor = 1.0 - (-dt / REFLOW_TAU).exp();
    let next = current + (target - current) * factor;
    if (next - target).length() < 0.01 {
        target
    } else {
        next
    }
}

fn thumbnail_rect(page: usize, rect: Rect, scroll_y: f32, page_count: usize) -> Option<Rect> {
    if page >= page_count {
        return None;
    }
    Some(slot_rect(page, rect, scroll_y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{RawInput, Vec2};

    #[test]
    fn flight_landing_factor_keeps_destinations_blank() {
        assert_eq!(flight_landing_factor(Duration::ZERO, true), 0.0);
        assert_eq!(flight_landing_factor(FLIGHT_DURATION / 2, true), 0.0);
        assert_eq!(
            flight_landing_factor(FLIGHT_DURATION + CROSSFADE_DURATION, true),
            1.0
        );
        assert_eq!(flight_landing_factor(Duration::ZERO, false), 1.0);
    }

    #[test]
    fn dismiss_reader_opacity_waits_for_flight_landing() {
        let ctx = egui::Context::default();
        let texture = ctx.load_texture(
            "test-flight",
            egui::ColorImage::new([1, 1], vec![Color32::WHITE]),
            Default::default(),
        );
        let flight = Flight {
            page: 0,
            texture,
            from: Rect::from_min_size(Pos2::ZERO, Vec2::splat(10.0)),
            to: Rect::from_min_size(Pos2::ZERO, Vec2::splat(10.0)),
        };
        let mut pages = PagesViewState::default();
        assert_eq!(pages.dismiss_reader_opacity(), 1.0);
        pages.transition = Some((Kind::Dismiss, Instant::now(), vec![flight]));
        assert_eq!(pages.dismiss_reader_opacity(), 0.0);
        pages.transition = Some((Kind::Dismiss, Instant::now(), Vec::new()));
        assert_eq!(pages.dismiss_reader_opacity(), 1.0);
    }

    #[test]
    fn dismiss_transition_hides_placeholder_slots() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::new(0.0, 104.0), Vec2::new(1280.0, 756.0));
        let mut pages = PagesViewState::default();
        pages.transition = Some((Kind::Dismiss, Instant::now(), Vec::new()));
        let full = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1280.0, 860.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        pages.ui(ui, rect, 26, |_| None);
                    },
                );
            },
        );
        let placeholder = Color32::from_rgb(0x2C, 0x2C, 0x2E);
        assert!(full.shapes.iter().all(|clipped| {
            !matches!(&clipped.shape, egui::Shape::Rect(r)
                if r.fill == Color32::WHITE || r.fill == placeholder)
        }));
    }

    #[test]
    fn drag_reflow_and_hole_follow_pointer() {
        let rect = Rect::from_min_size(Pos2::new(0.0, 104.0), Vec2::new(1280.0, 756.0));
        let mut drag = DragState::new(0, Pos2::ZERO, 10);
        assert_eq!(drag.preview_order(10), (0..10).collect::<Vec<_>>());
        drag.target = 3;
        assert_eq!(drag.preview_order(10), vec![1, 2, 3, 0, 4, 5, 6, 7, 8, 9]);
        assert_eq!(slot_from_pointer(slot_rect(7, rect, 0.0).center(), rect, 0.0, 10), 7);
        assert_eq!(slot_from_pointer(Pos2::new(-100.0, -100.0), rect, 0.0, 10), 0);
        assert_eq!(slot_from_pointer(Pos2::new(5000.0, 5000.0), rect, 0.0, 10), 9);
    }

    #[test]
    fn reflow_step_eases_toward_target_and_snaps() {
        let start = Vec2::new(0.0, 0.0);
        let target = Vec2::new(2.0, 1.0);
        let mid = reflow_step(start, target, 0.05);
        assert!(mid.x > 0.0 && mid.x < target.x);
        assert!(mid.y > 0.0 && mid.y < target.y);
        assert_eq!(reflow_step(mid, target, 1.0), target);
    }

    #[test]
    fn drag_drop_flight_lands_on_target_slot() {
        let rect = Rect::from_min_size(Pos2::new(0.0, 104.0), Vec2::new(1280.0, 756.0));
        let from = lifted_rect(Pos2::new(200.0, 300.0), rect, 0.0);
        let to = slot_rect(4, rect, 0.0);
        let mut drag = DragState::new(0, Pos2::new(200.0, 300.0), 10);
        drag.phase = DragPhase::Dropping {
            started: Instant::now() - DROP_DURATION,
            from,
            to,
            texture: None,
        };
        assert_eq!(drag.floating_rect(rect, 0.0), to);
    }

    #[test]
    fn scrolled_thumbnails_are_clipped_to_grid_rect() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::new(0.0, 104.0), Vec2::new(1280.0, 756.0));
        let mut pages = PagesViewState::default();
        // First row starts 60pt above the grid rect, as when scrolled down.
        pages.scroll_offset = 80.0;
        let full = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1280.0, 860.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        pages.ui(ui, rect, 26, |_| None);
                    },
                );
            },
        );
        assert!(!full.shapes.is_empty());
        for clipped in &full.shapes {
            assert!(
                clipped.clip_rect.min.y >= rect.min.y - 0.5
                    || clipped.shape.visual_bounding_rect().min.y >= rect.min.y - 0.5,
                "shape can paint above the pages grid: clip={:?} shape={:?}",
                clipped.clip_rect, clipped.shape
            );
        }
    }
}
