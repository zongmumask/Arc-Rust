//! egui migration of the old GPUI `crates/shell/src/batch_window.rs`.
//!
//! The window owns the three-column batch shell: task categories, the file
//! list, and the per-task options pane. Job execution is a later migration;
//! all entry points already go through `BatchState` so task/file prefill behaves
//! like `BatchWindowController.present`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{
    Align, Align2, Button, Color32, Context, CursorIcon, FontId, Id, IdSalt, Image, Layout, Pos2,
    Rect, Response, RichText, Sense, TextureHandle, Ui, Vec2,
};

use crate::icons::white_icon;
use crate::window_chrome::{self, SplitEdge};
use crate::theme::{ACCENT, TITLEBAR_HEIGHT, TRAFFIC_LIGHTS_WIDTH, accent_alpha};

const BATCH_SIDEBAR_WIDTH: f32 = 180.0;
const BATCH_INSPECTOR_WIDTH: f32 = 280.0;
const BATCH_SIDEBAR_MIN: f32 = 140.0;
const BATCH_SIDEBAR_MAX: f32 = 320.0;
const BATCH_INSPECTOR_MIN: f32 = 220.0;
const BATCH_INSPECTOR_MAX: f32 = 420.0;
const BATCH_CENTER_MIN: f32 = 400.0;
const TOOLBAR_ICON_SIZE: f32 = 16.0;
const TOOLBAR_BUTTON_SIZE: f32 = 28.0;

const LIBRARY_FOLDER_SVG: &[u8] = include_bytes!("../../../assets/svg/library_folder.svg");
const DELETE_SVG: &[u8] = include_bytes!("../../../assets/svg/delete.svg");
const PLACEHOLDER_SVG: &[u8] = include_bytes!("../../../assets/svg/placeholder.svg");
const TOOLS_BATCH_SVG: &[u8] = include_bytes!("../../../assets/svg/tools_batch.svg");
const TOOLS_OCR_SVG: &[u8] = include_bytes!("../../../assets/svg/tools_ocr.svg");
const TOOLS_MERGE_SVG: &[u8] = include_bytes!("../../../assets/svg/tools_merge.svg");
const EDIT_WATERMARK_SVG: &[u8] = include_bytes!("../../../assets/svg/edit_watermark.svg");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BatchTask {
    Ocr,
    Merge,
    Watermark,
}

impl BatchTask {
    pub const ALL: [Self; 3] = [Self::Ocr, Self::Merge, Self::Watermark];

    pub fn title(self) -> &'static str {
        match self {
            Self::Ocr => "OCR",
            Self::Merge => "Merge",
            Self::Watermark => "Watermark",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Ocr => "Recognize text in scanned PDFs",
            Self::Merge => "Combine multiple files into one PDF",
            Self::Watermark => "Add a watermark to documents",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Ocr | Self::Watermark => &["pdf"],
            Self::Merge => &["pdf", "jpg", "jpeg", "png"],
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Ocr => Icon::Ocr,
            Self::Merge => Icon::Merge,
            Self::Watermark => Icon::Watermark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Icon {
    Folder,
    Delete,
    Placeholder,
    Batch,
    Ocr,
    Merge,
    Watermark,
}

#[derive(Clone)]
struct IconSet {
    textures: HashMap<Icon, TextureHandle>,
}

impl IconSet {
    fn new(ctx: &Context) -> Self {
        let mut textures = HashMap::new();
        for (icon, bytes, name) in [
            (Icon::Folder, LIBRARY_FOLDER_SVG, "batch_folder"),
            (Icon::Delete, DELETE_SVG, "batch_delete"),
            (Icon::Placeholder, PLACEHOLDER_SVG, "batch_placeholder"),
            (Icon::Batch, TOOLS_BATCH_SVG, "batch_tools"),
            (Icon::Ocr, TOOLS_OCR_SVG, "batch_ocr"),
            (Icon::Merge, TOOLS_MERGE_SVG, "batch_merge"),
            (Icon::Watermark, EDIT_WATERMARK_SVG, "batch_watermark"),
        ] {
            if let Some(texture) = white_icon(ctx, bytes, name, TOOLBAR_ICON_SIZE) {
                textures.insert(icon, texture);
            }
        }
        Self { textures }
    }

    fn paint(ui: &Ui, icons: &Self, icon: Icon, rect: Rect, color: Color32) {
        if let Some(texture) = icons.textures.get(&icon) {
            ui.painter()
                .image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), color);
        }
    }

    fn tint_button(
        ui: &mut Ui,
        icons: &Self,
        icon: Icon,
        size: f32,
        color: Color32,
        hover: &str,
    ) -> Response {
        let image = icons
            .textures
            .get(&icon)
            .map(|texture| Image::new(texture).fit_to_exact_size(Vec2::splat(size)).tint(color));
        let button = match image {
            Some(image) => Button::new(image).frame(false).min_size(Vec2::splat(TOOLBAR_BUTTON_SIZE)),
            None => Button::new(hover).frame(false),
        };
        ui.add(button).on_hover_text(hover)
    }
}

#[derive(Clone)]
struct BatchFile {
    path: PathBuf,
    size: u64,
}

impl BatchFile {
    fn new(path: PathBuf) -> Option<Self> {
        let metadata = std::fs::metadata(&path).ok()?;
        metadata.is_file().then_some(Self { path, size: metadata.len() })
    }

    fn name(&self) -> String {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled")
            .to_string()
    }

    fn size_text(&self) -> String {
        if self.size >= 1024 * 1024 {
            format!("{:.1} MB", self.size as f64 / (1024.0 * 1024.0))
        } else if self.size >= 1024 {
            format!("{:.1} KB", self.size as f64 / 1024.0)
        } else {
            format!("{} B", self.size)
        }
    }
}

/// egui counterpart of the old GPUI `BatchWindow` singleton state.
///
/// The host application mounts this as an overlay or dedicated view and routes
/// `LibraryAction::BatchProcessing` / Tools popover tasks into `present`.
pub struct BatchState {
    task: BatchTask,
    files: Vec<BatchFile>,
    status: Option<String>,
    sidebar_width: f32,
    inspector_width: f32,
    sidebar_drag: bool,
    inspector_drag: bool,
    icons: Option<IconSet>,
    executor: Option<std::sync::Arc<dyn Fn(BatchTask, Vec<PathBuf>) -> String + Send + Sync>>,
}

impl Default for BatchState {
    fn default() -> Self {
        Self {
            task: BatchTask::Ocr,
            files: Vec::new(),
            status: None,
            sidebar_width: BATCH_SIDEBAR_WIDTH,
            inspector_width: BATCH_INSPECTOR_WIDTH,
            sidebar_drag: false,
            inspector_drag: false,
            icons: None,
            executor: None,
        }
    }
}

impl BatchState {
    /// Mirrors `BatchWindowController.present`: selects the task (when given)
    /// and prefills allowed files, then returns `true` if the window needs to
    /// be shown/raised.
    pub fn present(&mut self, task: Option<BatchTask>, initial_files: Vec<PathBuf>) -> bool {
        let mut changed = false;
        if let Some(task) = task {
            if self.task != task {
                self.task = task;
                self.status = None;
                changed = true;
            }
        }
        if !initial_files.is_empty() {
            let allowed = self.task.extensions();
            let before = self.files.len();
            for file in collect_files(initial_files, allowed) {
                if !self.files.iter().any(|item| item.path == file.path) {
                    self.files.push(file);
                }
            }
            if self.files.len() != before {
                self.status = None;
                changed = true;
            }
        }
        changed
    }

    pub fn set_executor(
        &mut self,
        executor: impl Fn(BatchTask, Vec<PathBuf>) -> String + Send + Sync + 'static,
    ) {
        self.executor = Some(std::sync::Arc::new(executor));
    }

    pub fn title(&self) -> String {
        format!("Batch Processing · {}", self.task.title())
    }

    /// Draw the full batch shell into `ui` (typically a floating egui Window).
    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let icons = self
            .icons
            .clone()
            .unwrap_or_else(|| IconSet::new(&ctx));
        self.icons = Some(icons.clone());
        let dark = ui.visuals().dark_mode;
        let fg = ui.visuals().text_color();
        let muted = ui.visuals().weak_text_color();
        let accent = ACCENT;
        let border = if dark {
            Color32::from_rgb(0x3B, 0x3B, 0x3D)
        } else {
            Color32::from_rgb(0xD6, 0xD6, 0xD8)
        };
        let content_bg = ui.visuals().panel_fill;
        let sidebar_bg = if dark {
            Color32::from_black_alpha(56)
        } else {
            Color32::from_white_alpha(31)
        };
        let card_bg = if dark {
            Color32::from_rgb(0x2C, 0x2C, 0x2E)
        } else {
            Color32::WHITE
        };
        let selected_bg = accent_alpha(41);

        let root = ui.max_rect();
        ui.painter().rect_filled(root, 0.0, content_bg);
        let sidebar_width = self.sidebar_width.clamp(BATCH_SIDEBAR_MIN, BATCH_SIDEBAR_MAX);
        let inspector_width = self.inspector_width.clamp(BATCH_INSPECTOR_MIN, BATCH_INSPECTOR_MAX);
        let center_min = Pos2::new(root.min.x + sidebar_width + BATCH_CENTER_MIN, root.min.y);

        // All three panes span the full height; the titlebar lives inside the
        // centre column so the side panes can reach the top edge.
        let sidebar_rect = Rect::from_min_size(root.min, Vec2::new(sidebar_width, root.height()));
        let titlebar_rect = Rect::from_min_max(
            Pos2::new(root.min.x + sidebar_width, root.min.y),
            Pos2::new(root.max.x - inspector_width, root.min.y + TITLEBAR_HEIGHT),
        );
        let center_rect = Rect::from_min_max(
            Pos2::new(titlebar_rect.min.x, titlebar_rect.max.y),
            Pos2::new(titlebar_rect.max.x, root.max.y),
        );
        let inspector_rect = Rect::from_min_max(
            Pos2::new(root.max.x - inspector_width, root.min.y),
            root.max,
        );

        ui.painter().rect_filled(sidebar_rect, 0.0, sidebar_bg);
        ui.painter().rect_filled(inspector_rect, 0.0, sidebar_bg);
        ui.painter().rect_filled(
            Rect::from_min_max(
                Pos2::new(titlebar_rect.min.x, root.min.y),
                Pos2::new(inspector_rect.min.x, titlebar_rect.max.y),
            ),
            0.0,
            content_bg,
        );

        let mut action = None;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(sidebar_rect)
                .layout(Layout::top_down(Align::LEFT)),
            |ui| {
                action = self.sidebar_ui(ui, &icons, fg, muted, accent, selected_bg);
            },
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(titlebar_rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                if let Some(titlebar_action) =
                    self.titlebar_ui(ui, &icons, fg, muted, dark)
                {
                    action = Some(titlebar_action);
                }
            },
        );
        // Only the gap between the title and the toolbar buttons is safe for
        // dragging the native window, leaving traffic lights and controls alone.
        let drag_start = titlebar_rect.min.x + TRAFFIC_LIGHTS_WIDTH + 150.0;
        let drag_end = titlebar_rect.max.x - 2.0 * TOOLBAR_BUTTON_SIZE - 24.0;
        if drag_end > drag_start {
            window_chrome::titlebar_gesture(
                &ctx,
                ui,
                "batch_titlebar",
                &[Rect::from_min_max(
                    Pos2::new(drag_start, titlebar_rect.min.y),
                    Pos2::new(drag_end, titlebar_rect.max.y),
                )],
            );
        }
        ui.advance_cursor_after_rect(titlebar_rect);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(center_rect)
                .layout(Layout::top_down(Align::LEFT)),
            |ui| {
                self.center_ui(ui, &icons, fg, muted, accent, card_bg, border);
            },
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inspector_rect)
                .layout(Layout::top_down(Align::LEFT)),
            |ui| {
                if let Some(inspector_action) =
                    self.inspector_ui(ui, &icons, fg, muted, border, accent)
                {
                    action = Some(inspector_action);
                }
            },
        );

        // Keep the centre column wide enough while dragging either split.
        window_chrome::vertical_split(
            ui,
            "batch-split-left",
            SplitEdge::Left,
            root.min.x + sidebar_width,
            root,
            &mut self.sidebar_drag,
            &mut self.sidebar_width,
            BATCH_SIDEBAR_MIN,
            BATCH_SIDEBAR_MAX.min((titlebar_rect.max.x - center_min.x).max(BATCH_SIDEBAR_MIN)),
        );
        window_chrome::vertical_split(
            ui,
            "batch-split-right",
            SplitEdge::Right,
            root.max.x - inspector_width,
            root,
            &mut self.inspector_drag,
            &mut self.inspector_width,
            BATCH_INSPECTOR_MIN,
            BATCH_INSPECTOR_MAX.min((root.max.x - center_min.x).max(BATCH_INSPECTOR_MIN)),
        );

        if let Some(action) = action {
            self.handle_action(action);
        }
    }

    fn handle_action(&mut self, action: BatchAction) {
        match action {
            BatchAction::SelectTask(task) => {
                if self.task != task {
                    self.task = task;
                    self.status = None;
                }
            }
            BatchAction::AddFiles => {
                let extensions = self.task.extensions();
                let dialog = rfd::FileDialog::new()
                    .add_filter("Supported", extensions);
                let picked = if self.task == BatchTask::Merge {
                    dialog.pick_files()
                } else {
                    dialog.pick_file().map(|file| vec![file])
                };
                if let Some(paths) = picked {
                    self.append_files(collect_files(paths, extensions));
                }
            }
            BatchAction::RemoveFile(path) => {
                self.files.retain(|file| file.path != path);
                self.status = None;
            }
            BatchAction::ClearFiles => {
                if !self.files.is_empty() {
                    self.files.clear();
                    self.status = None;
                }
            }
            BatchAction::Apply => {
                if self.files.is_empty() {
                    return;
                }
                let paths: Vec<PathBuf> = self.files.iter().map(|file| file.path.clone()).collect();
                self.status = Some(match self.executor.as_ref() {
                    Some(executor) => executor(self.task, paths),
                    None => "No batch executor configured".to_owned(),
                });
            }
        }
    }

    fn append_files(&mut self, files: Vec<BatchFile>) {
        let before = self.files.len();
        for file in files {
            if !self.files.iter().any(|item| item.path == file.path) {
                self.files.push(file);
            }
        }
        if self.files.len() != before {
            self.status = None;
        }
    }

    fn titlebar_ui(
        &self,
        ui: &mut Ui,
        icons: &IconSet,
        fg: Color32,
        muted: Color32,
        dark: bool,
    ) -> Option<BatchAction> {
        let mut action = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(10.0);
            ui.label(RichText::new("Batch Processing").font(FontId::proportional(13.0)))
                .on_hover_cursor(CursorIcon::Default);
            // Draw strong title using painter to match GPUI's semibold 13pt.
            ui.painter().text(
                Pos2::new(titlebar_text_x(ui), ui.max_rect().center().y),
                Align2::LEFT_CENTER,
                "Batch Processing",
                FontId::proportional(13.0),
                fg,
            );
            ui.label(RichText::new("•").size(10.0).color(muted));
            ui.label(RichText::new(self.task.title()).size(12.0).color(muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(10.0);
                if IconSet::tint_button(
                    ui,
                    icons,
                    Icon::Delete,
                    TOOLBAR_ICON_SIZE,
                    fg,
                    "Clear files",
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
                {
                    action = Some(BatchAction::ClearFiles);
                }
                if IconSet::tint_button(
                    ui,
                    icons,
                    Icon::Folder,
                    TOOLBAR_ICON_SIZE,
                    fg,
                    "Add files",
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
                {
                    action = Some(BatchAction::AddFiles);
                }
            });
            let _ = dark;
        });
        action
    }

    fn sidebar_ui(
        &self,
        ui: &mut Ui,
        icons: &IconSet,
        fg: Color32,
        muted: Color32,
        accent: Color32,
        selected_bg: Color32,
    ) -> Option<BatchAction> {
        // Reserve the native traffic-light row.
        ui.add_space(TITLEBAR_HEIGHT + 14.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut action = None;
        for task in BatchTask::ALL {
            let active = self.task == task;
            let rect = ui.available_rect_before_wrap();
            let row_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width() - 20.0, 28.0));
            let row = row_rect.translate(Vec2::new(10.0, 0.0));
            let response = ui.interact(
                row,
                Id::unique(IdSalt::new(("batch-task", task))),
                Sense::click(),
            );
            if active || response.hovered() {
                ui.painter().rect_filled(row, 6.0, selected_bg);
            }
            IconSet::paint(
                ui,
                icons,
                task.icon(),
                Rect::from_min_size(
                    Pos2::new(row.min.x + 10.0, row.center().y - 8.0),
                    Vec2::splat(16.0),
                ),
                if active { accent } else { muted },
            );
            ui.painter().text(
                Pos2::new(row.min.x + 32.0, row.center().y),
                Align2::LEFT_CENTER,
                task.title(),
                FontId::proportional(13.0),
                if active { fg } else { muted },
            );
            ui.advance_cursor_after_rect(row_rect);
            if response.clicked() {
                action = Some(BatchAction::SelectTask(task));
            }
        }
        action
    }

    fn center_ui(
        &mut self,
        ui: &mut Ui,
        icons: &IconSet,
        fg: Color32,
        muted: Color32,
        accent: Color32,
        card_bg: Color32,
        border: Color32,
    ) {
        let available = ui.available_rect_before_wrap();
        let summary_h = 34.0;
        let list_rect = Rect::from_min_max(
            available.min,
            Pos2::new(available.max.x, available.max.y - summary_h),
        );
        let mut action = None;
        if self.files.is_empty() {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(list_rect)
                    .layout(Layout::top_down(Align::Center)),
                |ui| {
                    // Center the empty state vertically within the list area.
                    ui.add_space((list_rect.height() - 96.0 - 12.0 - 28.0 - 12.0 - 18.0).max(0.0) * 0.5);
                    let center_x = list_rect.center().x;
                    IconSet::paint(
                        ui,
                        icons,
                        Icon::Batch,
                        Rect::from_center_size(
                            Pos2::new(center_x, ui.cursor().top() + 48.0),
                            Vec2::splat(96.0),
                        ),
                        muted,
                    );
                    ui.add_space(96.0 + 12.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("Drag and drop files here").size(13.0).color(muted));
                        ui.add_space(12.0);
                        let button = Button::new("Add Files")
                            .min_size(Vec2::new(96.0, 28.0))
                            .fill(accent)
                            .stroke(egui::Stroke::NONE);
                        let response = ui.add(button).on_hover_cursor(CursorIcon::PointingHand);
                        if response.clicked() {
                            action = Some(BatchAction::AddFiles);
                        }
                    });
                },
            );
        } else {
            crate::scrollbar::ArcScrollArea::vertical()
                .id_salt("batch_file_list")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.add_space(10.0);
                    for file in &self.files {
                        let row_rect = ui.available_rect_before_wrap();
                        let row = Rect::from_min_size(
                            Pos2::new(row_rect.min.x + 10.0, row_rect.min.y),
                            Vec2::new((row_rect.width() - 20.0).max(0.0), 60.0),
                        );
                        ui.painter().rect_filled(row, 6.0, card_bg);
                        ui.painter().rect_stroke(
                            row,
                            6.0,
                            egui::Stroke::new(1.0, border),
                            egui::StrokeKind::Outside,
                        );
                        IconSet::paint(
                            ui,
                            icons,
                            Icon::Placeholder,
                            Rect::from_min_size(
                                Pos2::new(row.min.x + 10.0, row.center().y - 18.0),
                                Vec2::splat(36.0),
                            ),
                            muted,
                        );
                        let text_x = row.min.x + 56.0;
                        let text_w = (row.max.x - text_x - 104.0).max(40.0);
                        ui.painter().text(
                            Pos2::new(text_x, row.center().y - 7.0),
                            Align2::LEFT_CENTER,
                            truncate_label(&file.name(), text_w, 13.0),
                            FontId::proportional(13.0),
                            fg,
                        );
                        ui.painter().text(
                            Pos2::new(text_x, row.center().y + 10.0),
                            Align2::LEFT_CENTER,
                            file.size_text(),
                            FontId::proportional(11.0),
                            muted,
                        );
                        ui.painter().text(
                            Pos2::new(row.max.x - 34.0, row.center().y),
                            Align2::RIGHT_CENTER,
                            "All Pages",
                            FontId::proportional(11.0),
                            muted,
                        );
                        let remove_rect = Rect::from_min_size(
                            Pos2::new(row.max.x - 28.0, row.center().y - 12.0),
                            Vec2::splat(24.0),
                        );
                        let path = file.path.clone();
                        let remove = ui
                            .interact(
                                remove_rect,
                                Id::unique(IdSalt::new(("batch-file-remove", &path))),
                                Sense::click(),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand);
                        if remove.hovered() {
                            ui.painter()
                                .rect_filled(remove_rect, 4.0, Color32::from_black_alpha(15));
                        }
                        IconSet::paint(
                            ui,
                            icons,
                            Icon::Delete,
                            Rect::from_center_size(remove_rect.center(), Vec2::splat(14.0)),
                            muted,
                        );
                        if remove.clicked() {
                            action = Some(BatchAction::RemoveFile(path));
                        }
                        ui.advance_cursor_after_rect(Rect::from_min_size(
                            row_rect.min,
                            Vec2::new(row_rect.width(), 66.0),
                        ));
                    }
                    ui.add_space(10.0);
                });
        }

        let summary_rect = Rect::from_min_max(
            Pos2::new(available.min.x, available.max.y - summary_h),
            available.max,
        );
        let summary = if self.files.is_empty() {
            "No files added".to_owned()
        } else {
            self.summary()
        };
        ui.painter().text(
            Pos2::new(summary_rect.min.x + 14.0, summary_rect.center().y),
            Align2::LEFT_CENTER,
            summary,
            FontId::proportional(12.0),
            muted,
        );
        if let Some(action) = action {
            self.handle_action(action);
        }
    }

    fn inspector_ui(
        &self,
        ui: &mut Ui,
        icons: &IconSet,
        fg: Color32,
        muted: Color32,
        border: Color32,
        accent: Color32,
    ) -> Option<BatchAction> {
        let mut action = None;
        // Traffic-light row, then the task header.
        ui.add_space(TITLEBAR_HEIGHT);
        let header_rect = ui.available_rect_before_wrap();
        let header = Rect::from_min_size(header_rect.min, Vec2::new(header_rect.width(), 44.0));
        ui.painter().line_segment(
            [Pos2::new(header.min.x, header.max.y), Pos2::new(header.max.x, header.max.y)],
            egui::Stroke::new(1.0, border),
        );
        IconSet::paint(
            ui,
            icons,
            self.task.icon(),
            Rect::from_min_size(
                Pos2::new(header.min.x + 16.0, header.center().y - 9.0),
                Vec2::splat(18.0),
            ),
            accent,
        );
        ui.painter().text(
            Pos2::new(header.min.x + 42.0, header.center().y),
            Align2::LEFT_CENTER,
            self.task.title(),
            FontId::proportional(13.0),
            fg,
        );
        ui.advance_cursor_after_rect(header);

        ui.add_space(16.0);
        ui.label(RichText::new(self.task.subtitle()).size(12.0).color(muted));
        ui.advance_cursor_after_rect(Rect::from_min_size(
            Pos2::new(header.min.x, header.max.y + 16.0),
            Vec2::new(header.width(), 18.0),
        ));

        // Apply button pinned to the bottom of the inspector.
        let remaining = ui.available_height();
        let status_h = if self.status.is_some() { 28.0 } else { 0.0 };
        ui.add_space((remaining - 46.0 - status_h).max(0.0));
        let apply_rect = Rect::from_min_size(
            Pos2::new(header.min.x + 16.0, ui.cursor().top()),
            Vec2::new((header.width() - 32.0).max(0.0), 30.0),
        );
        let enabled = !self.files.is_empty();
        let fill = if enabled {
            accent
        } else {
            accent.gamma_multiply(0.45)
        };
        let text_color = if enabled {
            Color32::WHITE
        } else {
            Color32::from_white_alpha(230)
        };
        ui.painter().rect_filled(apply_rect, 6.0, fill);
        ui.painter().text(
            apply_rect.center(),
            Align2::CENTER_CENTER,
            "Apply",
            FontId::proportional(13.0),
            text_color,
        );
        if enabled {
            let apply = ui
                .interact(
                    apply_rect,
                    Id::unique(IdSalt::new("batch-apply")),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            if apply.clicked() {
                action = Some(BatchAction::Apply);
            }
        }
        ui.advance_cursor_after_rect(apply_rect);
        if let Some(status) = &self.status {
            ui.add_space(12.0);
            ui.label(RichText::new(status).size(11.0).color(muted));
        }
        action
    }

    fn summary(&self) -> String {
        let total = self.files.iter().map(|file| file.size).sum::<u64>();
        let megabytes = total as f64 / (1024.0 * 1024.0);
        let megabyte_text = if megabytes < 0.05 {
            "0".to_string()
        } else if megabytes < 10.0 {
            format!("{megabytes:.1}")
        } else {
            format!("{megabytes:.0}")
        };
        format!("{} selected files · {} MB total", self.files.len(), megabyte_text)
    }
}

enum BatchAction {
    SelectTask(BatchTask),
    AddFiles,
    RemoveFile(PathBuf),
    ClearFiles,
    Apply,
}

fn titlebar_text_x(ui: &Ui) -> f32 {
    ui.max_rect().min.x + 10.0
}

fn truncate_label(text: &str, max_width: f32, font_size: f32) -> String {
    let max_chars = ((max_width / (font_size * 0.55)).floor() as usize).max(3);
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn collect_files(paths: Vec<PathBuf>, extensions: &[&str]) -> Vec<BatchFile> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let Ok(children) = std::fs::read_dir(&path) else {
                continue;
            };
            for child in children.flatten() {
                push_batch_file(&mut files, child.path(), extensions);
            }
        } else {
            push_batch_file(&mut files, path, extensions);
        }
    }
    files
}

fn push_batch_file(files: &mut Vec<BatchFile>, path: PathBuf, extensions: &[&str]) {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase());
    let Some(extension) = extension else {
        return;
    };
    if !extensions.iter().any(|allowed| *allowed == extension) {
        return;
    }
    if let Some(file) = BatchFile::new(path) {
        files.push(file);
    }
}

#[allow(dead_code)]
fn _assert_path_import(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn present_filters_and_deduplicates_files() {
        let mut state = BatchState::default();
        let dir = std::env::temp_dir().join(format!("arc-batch-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let pdf = dir.join("sample.pdf");
        let txt = dir.join("notes.txt");
        std::fs::write(&pdf, b"%PDF-1.4").unwrap();
        std::fs::write(&txt, b"text").unwrap();
        state.present(Some(BatchTask::Ocr), vec![dir.clone(), pdf.clone()]);
        assert_eq!(state.files.len(), 1);
        assert_eq!(state.files[0].path, pdf);
        assert_eq!(state.task, BatchTask::Ocr);
        state.present(Some(BatchTask::Merge), vec![pdf.clone(), txt.clone()]);
        assert_eq!(state.task, BatchTask::Merge);
        assert_eq!(state.files.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_shell_draws() {
        let ctx = Context::default();
        let mut state = BatchState::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1120.0, 680.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            state.ui(ui);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    }
}
