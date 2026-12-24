use egui::{Color32, Context, Pos2, Rect, TextureHandle, Ui, Vec2};
use futures::channel::oneshot;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::canvas::ReaderState;
use crate::navigation::NavigationState;
use crate::theme::{ACCENT, TOOLBAR_ICON_SIZE};
use arc_pdf_worker::{ActorError, DocumentInfo, PdfiumActor};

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
    Info(DocumentInfo),
    Bytes(Vec<u8>),
}

struct PageTask {
    kind: PageTaskKind,
    poll: Box<dyn FnMut() -> Option<PageTaskResult> + Send>,
}

impl PageTask {
    fn unit<T: Send + 'static>(
        mut rx: oneshot::Receiver<Result<T, ActorError>>,
        kind: PageTaskKind,
    ) -> Self {
        Self {
            kind,
            poll: Box::new(move || match rx.try_recv() {
                Ok(Some(Ok(_))) => Some(PageTaskResult::Ok),
                Ok(None) => None,
                _ => Some(PageTaskResult::Failed),
            }),
        }
    }

    fn bool(
        mut rx: oneshot::Receiver<Result<bool, ActorError>>,
        kind: PageTaskKind,
    ) -> Self {
        Self {
            kind,
            poll: Box::new(move || match rx.try_recv() {
                Ok(Some(Ok(true))) => Some(PageTaskResult::Ok),
                Ok(None) => None,
                _ => Some(PageTaskResult::Failed),
            }),
        }
    }

    fn info(
        mut rx: oneshot::Receiver<Result<DocumentInfo, ActorError>>,
        select: Option<usize>,
        reorder: Option<(usize, usize)>,
    ) -> Self {
        Self {
            kind: PageTaskKind::Reload { select, reorder },
            poll: Box::new(move || match rx.try_recv() {
                Ok(Some(Ok(info))) => Some(PageTaskResult::Info(info)),
                Ok(None) => None,
                _ => Some(PageTaskResult::Failed),
            }),
        }
    }

    fn bytes(
        mut rx: oneshot::Receiver<Result<Vec<u8>, ActorError>>,
        kind: PageTaskKind,
    ) -> Self {
        Self {
            kind,
            poll: Box::new(move || match rx.try_recv() {
                Ok(Some(Ok(bytes))) => Some(PageTaskResult::Bytes(bytes)),
                Ok(None) => None,
                _ => Some(PageTaskResult::Failed),
            }),
        }
    }

    fn select_after<T: Send + 'static>(
        mut rx: oneshot::Receiver<Result<T, ActorError>>,
        page: usize,
    ) -> Self {
        Self {
            kind: PageTaskKind::Mutate,
            poll: Box::new(move || match rx.try_recv() {
                Ok(Some(Ok(_))) => Some(PageTaskResult::Select(page)),
                Ok(None) => None,
                _ => Some(PageTaskResult::Failed),
            }),
        }
    }

    fn batch(work: impl FnOnce() -> bool + Send + 'static, kind: PageTaskKind) -> Self {
        let (tx, rx) = oneshot::channel::<Result<bool, ActorError>>();
        std::thread::spawn(move || {
            let _ = tx.send(Ok(work()));
        });
        Self::bool(rx, kind)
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
    drag: Option<(usize, usize)>,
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
        self.drag = None;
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

    pub fn insert_page(&mut self, actor: &PdfiumActor, page_count: usize, size: arc_pdf_model::Size) {
        let anchor = self.action_anchor(page_count);
        let rx = actor.insert_blank_page(anchor + 1, size.width, size.height);
        self.tasks.push(PageTask::select_after(rx, anchor + 1));
    }

    pub fn append_file(&mut self, actor: &PdfiumActor, page_count: usize) -> Option<String> {
        let path = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .pick_file()?;
        let anchor = self.action_anchor(page_count);
        let rx = actor.append_pages(path, anchor + 1);
        self.tasks.push(PageTask::unit(rx, PageTaskKind::Mutate));
        Some("Appending pages…".to_owned())
    }

    pub fn rotate_selected(&mut self, actor: &PdfiumActor) {
        let indices = self.selected_indices();
        if indices.is_empty() {
            return;
        }
        let actor = actor.clone();
        let task = PageTask::batch(
            move || {
                indices.into_iter().any(|index| {
                    matches!(
                        futures::executor::block_on(actor.rotate_page(index)),
                        Ok(Ok(true))
                    )
                })
            },
            PageTaskKind::Mutate,
        );
        self.tasks.push(task);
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

    pub fn paste_after_anchor(&mut self, actor: &PdfiumActor, page_count: usize) {
        let Some((data, count)) = self.clipboard.clone() else {
            return;
        };
        let anchor = self.action_anchor(page_count);
        let rx = actor.insert_pages_from_bytes(data, anchor + 1, count);
        self.tasks.push(PageTask::unit(rx, PageTaskKind::Mutate));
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

    pub fn delete_selected(&mut self, actor: &PdfiumActor, page_count: usize) {
        let indices = self.selected_indices();
        if indices.is_empty() {
            return;
        }
        if indices.len() >= page_count {
            self.error = Some("Cannot delete all pages".to_owned());
            return;
        }
        let actor = actor.clone();
        let task = PageTask::batch(
            move || {
                indices.into_iter().rev().any(|index| {
                    matches!(
                        futures::executor::block_on(actor.delete_page(index)),
                        Ok(Ok(true))
                    )
                })
            },
            PageTaskKind::Mutate,
        );
        self.tasks.push(task);
    }

    pub fn commit_move(&mut self, actor: &PdfiumActor, from: usize, to: usize) {
        if from == to {
            return;
        }
        let rx = actor.move_page(from, to);
        self.tasks.push(PageTask::bool(rx, PageTaskKind::Mutate));
        self.pending_reorder = Some((from, to));
    }

    pub fn poll_tasks(
        &mut self,
        ctx: &Context,
        actor: &PdfiumActor,
        reader: &mut Option<ReaderState>,
        nav: &mut NavigationState,
    ) -> Option<String> {
        let mut remaining = Vec::new();
        let mut status = None;
        for mut task in std::mem::take(&mut self.tasks) {
            match (task.poll)() {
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

        let display_order = self.display_order(page_count);
        let (item_width, item_height) = grid_metrics(rect.width());
        let stride_x = item_width + GAP;
        let stride_y = item_height + GAP;
        let mut drag_commit = None;

        for (slot, &page) in display_order.iter().enumerate() {
            let Some(thumb_rect) = slot_rect(slot, rect, self.scroll_offset) else {
                continue;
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
            if response.drag_started() {
                self.drag = Some((page, page));
            }
            if response.dragged() || response.drag_stopped() {
                if let Some((source, _)) = self.drag {
                    if let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
                        let x = (pointer.x - rect.min.x) - INSET_X;
                        let y = (pointer.y - rect.min.y + self.scroll_offset) - INSET_Y;
                        let col = (x / stride_x).floor().max(0.0) as usize;
                        let row = (y / stride_y).floor().max(0.0) as usize;
                        let target = (row * COLUMNS + col).min(page_count.saturating_sub(1));
                        self.drag = Some((source, target));
                    }
                }
            }
            if response.drag_stopped() {
                if let Some((from, to)) = self.drag.take() {
                    if from != to {
                        drag_commit = Some((from, to));
                    }
                }
            }

            let selected = self.selected.contains(&page);
            let dragging_source = self.drag.is_some_and(|(source, _)| source == page);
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
            slot_painter.rect_filled(
                thumb_rect,
                4.0,
                if dark {
                    Color32::from_rgb(0x2C, 0x2C, 0x2E)
                } else {
                    Color32::WHITE
                },
            );
            if let Some(texture) = thumbnails(page) {
                let fit = (thumb_rect.width() / texture.resolution_vec2().x.max(1.0))
                    .min(thumb_rect.height() / texture.resolution_vec2().y.max(1.0))
                    .min(1.0);
                let image_rect = Rect::from_center_size(
                    thumb_rect.center(),
                    texture.resolution_vec2() * fit,
                );
                let tint = if dragging_source {
                    Color32::from_white_alpha(90)
                } else {
                    Color32::WHITE
                };
                slot_painter.image(
                    texture.id(),
                    image_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    tint,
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
        self.paint_flights(ui.painter());
        PageUiOutput { exit, drag_commit }
    }

    fn display_order(&self, page_count: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..page_count).collect();
        if let Some((source, target)) = self.drag {
            if source < order.len() && target < order.len() {
                let page = order.remove(source);
                order.insert(target, page);
            }
        }
        order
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

fn slot_rect(slot: usize, rect: Rect, scroll_y: f32) -> Option<Rect> {
    let (item_width, item_height) = grid_metrics(rect.width());
    let col = slot % COLUMNS;
    let row = slot / COLUMNS;
    Some(Rect::from_min_size(
        Pos2::new(
            rect.min.x + INSET_X + col as f32 * (item_width + GAP),
            rect.min.y + INSET_Y + row as f32 * (item_height + GAP) - scroll_y,
        ),
        Vec2::new(item_width, item_width * ASPECT),
    ))
}

fn thumbnail_rect(page: usize, rect: Rect, scroll_y: f32, page_count: usize) -> Option<Rect> {
    if page >= page_count {
        return None;
    }
    slot_rect(page, rect, scroll_y)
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
