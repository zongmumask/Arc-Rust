//! egui replacement for the GPUI `LibraryWindow`.
//!
//! The layout follows `crates/shell/src/library.rs`: optional left sidebar,
//! toolbar, gallery/list browser, recent/starred sources, search, sort menu,
//! view toggle and first-page thumbnails.

use arc_pdf_library::{
    self as library, GeneratedThumbnail, RecentEntry, ThumbnailKey, ThumbnailKind,
};
use egui::{
    Button, Color32, ColorImage, Context, Id, IdSalt, Image, Pos2, Rect, Response, Sense,
    TextureHandle, TextureOptions, Ui, Vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::theme::{
    accent_alpha, ACCENT, TITLEBAR_HEIGHT, TRAFFIC_LIGHTS_WIDTH, TOOLBAR_ICON_SIZE,
};
use crate::icons::white_icon;

const SIDEBAR_MIN: f32 = 180.0;
const SIDEBAR_MAX: f32 = 400.0;
const SIDEBAR_WIDTH: f32 = 220.0;
const BROWSER_MIN: f32 = 400.0;
const CONTENT_MARGIN: f32 = 36.0;
const CARD_WIDTH: f32 = 180.0;
const CARD_HEIGHT: f32 = 270.0;
const CARD_GAP: f32 = 20.0;
const GRID_COLUMNS: usize = 4;

const LIBRARY_RECENT_SVG: &[u8] = include_bytes!("../../../assets/svg/library_recent.svg");
const LIBRARY_STARRED_SVG: &[u8] = include_bytes!("../../../assets/svg/library_starred.svg");
const LIBRARY_FOLDER_SVG: &[u8] = include_bytes!("../../../assets/svg/library_folder.svg");
const LIBRARY_SORT_SVG: &[u8] = include_bytes!("../../../assets/svg/library_sort_arrows.svg");
const LIBRARY_SIDEBAR_SVG: &[u8] = include_bytes!("../../../assets/svg/library_sidebar.svg");
const MODE_PAGES_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_pages.svg");
const LIST_BULLET_SVG: &[u8] = include_bytes!("../../../assets/svg/list_bullet.svg");
const TOOLS_BATCH_SVG: &[u8] = include_bytes!("../../../assets/svg/tools_batch.svg");
const STAR_SVG: &[u8] = include_bytes!("../../../assets/svg/star.svg");
const STAR_FILL_SVG: &[u8] = include_bytes!("../../../assets/svg/star_fill.svg");
const LIBRARY_SEARCH_SVG: &[u8] = include_bytes!("../../../assets/svg/library_search.svg");
const DELETED_FILE_SVG: &[u8] = include_bytes!("../../../assets/svg/deleted_file.svg");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum LibrarySource {
    Recent,
    Starred,
}

impl LibrarySource {
    fn title(self) -> &'static str {
        match self {
            Self::Recent => "Recents",
            Self::Starred => "Starred",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewStyle {
    Gallery,
    List,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortOption {
    Name,
    CreatedDate,
    ModifiedDate,
    Size,
    Kind,
}

impl SortOption {
    const ALL: [Self; 5] = [
        Self::Name,
        Self::CreatedDate,
        Self::ModifiedDate,
        Self::Size,
        Self::Kind,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::CreatedDate => "Created Date",
            Self::ModifiedDate => "Modified Date",
            Self::Size => "Size",
            Self::Kind => "Kind",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Icon {
    Recent,
    Starred,
    Folder,
    Sort,
    Sidebar,
    Gallery,
    List,
    Batch,
    Star,
    StarFill,
    Deleted,
    Search,
}

struct IconSet {
    textures: HashMap<Icon, TextureHandle>,
}

impl IconSet {
    fn new(ctx: &Context) -> Self {
        let mut textures = HashMap::new();
        for (icon, bytes, name) in [
            (Icon::Recent, LIBRARY_RECENT_SVG, "lib_recent"),
            (Icon::Starred, LIBRARY_STARRED_SVG, "lib_starred"),
            (Icon::Folder, LIBRARY_FOLDER_SVG, "lib_folder"),
            (Icon::Sort, LIBRARY_SORT_SVG, "lib_sort"),
            (Icon::Sidebar, LIBRARY_SIDEBAR_SVG, "lib_sidebar"),
            (Icon::Gallery, MODE_PAGES_SVG, "lib_gallery"),
            (Icon::List, LIST_BULLET_SVG, "lib_list"),
            (Icon::Batch, TOOLS_BATCH_SVG, "lib_batch"),
            (Icon::Star, STAR_SVG, "lib_star"),
            (Icon::StarFill, STAR_FILL_SVG, "lib_star_fill"),
            (Icon::Deleted, DELETED_FILE_SVG, "lib_deleted"),
            (Icon::Search, LIBRARY_SEARCH_SVG, "lib_search"),
        ] {
            if let Some(texture) = white_icon(ctx, bytes, name, TOOLBAR_ICON_SIZE) {
                textures.insert(icon, texture);
            }
        }
        Self { textures }
    }

    fn paint(self_: &Self, ui: &Ui, icon: Icon, rect: Rect, color: Color32) {
        if let Some(texture) = self_.textures.get(&icon) {
            ui.painter().image(
                texture.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                color,
            );
        }
    }
}


pub enum LibraryAction {
    OpenPath(PathBuf),
    OpenFileDialog,
    BatchProcessing,
}

pub struct LibraryState {
    source: LibrarySource,
    style: ViewStyle,
    sort: SortOption,
    search: String,
    sidebar_open: bool,
    sidebar_width: f32,
    sidebar_drag: bool,
    entries: Vec<RecentEntry>,
    thumbnails: HashMap<ThumbnailKey, TextureHandle>,
    thumbnail_pending: HashSet<ThumbnailKey>,
    thumbnail_tx: Sender<(ThumbnailKey, GeneratedThumbnail)>,
    thumbnail_rx: Receiver<(ThumbnailKey, GeneratedThumbnail)>,
    icons: Option<IconSet>,
    missing_icon: Option<TextureHandle>,
}

impl Default for LibraryState {
    fn default() -> Self {
        let (thumbnail_tx, thumbnail_rx) = mpsc::channel();
        Self {
            source: LibrarySource::Recent,
            style: ViewStyle::Gallery,
            sort: SortOption::ModifiedDate,
            search: String::new(),
            sidebar_open: true,
            sidebar_width: SIDEBAR_WIDTH,
            sidebar_drag: false,
            entries: library::load(),
            thumbnails: HashMap::new(),
            thumbnail_pending: HashSet::new(),
            thumbnail_tx,
            thumbnail_rx,
            icons: None,
            missing_icon: None,
        }
    }
}

impl LibraryState {
    pub fn sidebar_width(&self) -> f32 {
        if self.sidebar_open {
            self.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
        } else {
            0.0
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) -> Option<LibraryAction> {
        let ctx = ui.ctx().clone();
        let icons = self.icons.get_or_insert_with(|| IconSet::new(&ctx));
        let _ = icons;
        let missing_icon = self.missing_icon.get_or_insert_with(|| {
            crate::icons::white_icon(&ctx, DELETED_FILE_SVG, "lib_missing", 96.0)
                .unwrap_or_else(|| {
                    ctx.load_texture(
                        "lib_missing_fallback",
                        ColorImage::new([1, 1], vec![Color32::TRANSPARENT]),
                        TextureOptions::LINEAR,
                    )
                })
        });
        let _ = missing_icon;
        self.poll_thumbnails(&ctx);
        let mut action = None;

        let root = ui.max_rect();
        // On macOS the native window background and glass provide the base
        // material. Elsewhere egui paints the full-window background.
        #[cfg(not(target_os = "macos"))]
        ui.painter()
            .rect_filled(root, 0.0, ui.visuals().panel_fill);
        let sidebar_width = self.sidebar_width();
        let titlebar_rect = Rect::from_min_size(
            root.min,
            Vec2::new(root.width(), TITLEBAR_HEIGHT),
        );

        // The sidebar area stays transparent so the native glass behind egui
        // remains visible. Everything to its right is painted by egui.
        let chrome_start = root.min.x + sidebar_width;
        let titlebar_right = Rect::from_min_max(
            Pos2::new(chrome_start, titlebar_rect.min.y),
            titlebar_rect.max,
        );
        let content_rect = Rect::from_min_max(
            Pos2::new(chrome_start, titlebar_rect.max.y),
            root.max,
        );
        ui.painter()
            .rect_filled(titlebar_right, 0.0, ui.visuals().panel_fill);
        ui.painter()
            .rect_filled(content_rect, 0.0, ui.visuals().panel_fill);

        let titlebar_action = ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(titlebar_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| self.titlebar_ui(ui),
        );
        if let Some(selected) = titlebar_action.inner {
            action = Some(selected);
        }
        ui.advance_cursor_after_rect(titlebar_rect);

        let drag_start_x = root.min.x
            + if self.sidebar_open { sidebar_width } else { TRAFFIC_LIGHTS_WIDTH };
        let titlebar_drag_rect = Rect::from_min_max(
            Pos2::new(drag_start_x, titlebar_rect.min.y),
            Pos2::new((root.max.x - 420.0).max(drag_start_x + 40.0), titlebar_rect.max.y),
        );
        crate::window_chrome::titlebar_gesture(
            &ctx,
            ui,
            "library_titlebar",
            &[titlebar_drag_rect],
        );

        ui.horizontal_top(|ui| {
            // No default item spacing between the sidebar and browser: that gap
            // was rendering as a second divider next to the glass edge.
            ui.spacing_mut().item_spacing.x = 0.0;
            if self.sidebar_open {
                let width = self.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                ui.allocate_ui_with_layout(
                    Vec2::new(width, ui.available_height()),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        if let Some(selected) = self.sidebar_ui(ui) {
                            action = Some(selected);
                        }
                    },
                );
            }
            ui.vertical(|ui| {
                if let Some(selected) = self.browser_ui(ui) {
                    action = Some(selected);
                }
            });
        });

        if self.sidebar_open {
            crate::window_chrome::vertical_split(
                ui,
                "library-sidebar-resize",
                crate::window_chrome::SplitEdge::Left,
                root.min.x + sidebar_width,
                root,
                &mut self.sidebar_drag,
                &mut self.sidebar_width,
                SIDEBAR_MIN,
                SIDEBAR_MAX,
            );
        }

        if self.sidebar_open {
            let button_rect = Rect::from_min_max(
                Pos2::new(root.min.x + 10.0, root.max.y - 38.0),
                Pos2::new(root.min.x + sidebar_width - 10.0, root.max.y - 8.0),
            );
            let response = ui.interact(
                button_rect,
                Id::unique(IdSalt::new("library-batch-processing")),
                Sense::click(),
            );
            if response.hovered() {
                ui.painter().rect_filled(button_rect, 6.0, accent_alpha(18));
            }
            let icons = self.icons.as_ref().expect("icons initialized");
            IconSet::paint(
                icons,
                ui,
                Icon::Batch,
                Rect::from_min_size(
                    Pos2::new(button_rect.min.x + 8.0, button_rect.center().y - 8.0),
                    Vec2::splat(16.0),
                ),
                ui.visuals().text_color(),
            );
            ui.painter().text(
                Pos2::new(button_rect.min.x + 32.0, button_rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Batch Processing",
                egui::FontId::proportional(13.0),
                ui.visuals().text_color(),
            );
            if response.clicked() {
                action = Some(LibraryAction::BatchProcessing);
            }
        }
        action
    }

    fn sidebar_ui(&mut self, ui: &mut Ui) -> Option<LibraryAction> {
        let icons = self.icons.as_ref()?;
        ui.add_space(4.0);

        let starred_count = self.entries.iter().filter(|entry| entry.starred).count();
        for (source, label, count, icon) in [
            (LibrarySource::Recent, "Recents", self.entries.len(), Icon::Recent),
            (LibrarySource::Starred, "Starred", starred_count, Icon::Starred),
        ] {
            let selected = self.source == source;
            let rect = ui.available_rect_before_wrap();
            let row_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 28.0));
            let response = ui.interact(row_rect, Id::unique(IdSalt::new(("library-source", source))), Sense::click());
            let accent = ACCENT;
            let fg = if selected { accent } else { ui.visuals().text_color() };
            let bg_rect = Rect::from_min_max(
                Pos2::new(row_rect.min.x + 10.0, row_rect.min.y),
                Pos2::new(row_rect.max.x - 10.0, row_rect.max.y),
            );
            if selected {
                ui.painter().rect_filled(bg_rect, 6.0, accent_alpha(38));
            } else if response.hovered() {
                ui.painter().rect_filled(bg_rect, 6.0, accent_alpha(18));
            }
            IconSet::paint(
                icons,
                ui,
                icon,
                Rect::from_min_size(
                    Pos2::new(row_rect.min.x + 10.0, row_rect.min.y + 6.0),
                    Vec2::splat(16.0),
                ),
                fg,
            );
            ui.painter().text(
                Pos2::new(row_rect.min.x + 34.0, row_rect.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(13.0),
                fg,
            );
            if count > 0 {
                ui.painter().text(
                    Pos2::new(row_rect.max.x - 10.0, row_rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    count.to_string(),
                    egui::FontId::proportional(12.0),
                    fg,
                );
            }
            ui.advance_cursor_after_rect(row_rect);
            ui.add_space(4.0);
            if response.clicked() {
                self.source = source;
            }
        }

        None
    }

    /// Title bar contents, sharing the row with the native traffic lights.
    ///
    /// Left: traffic-light gap, sidebar toggle aligned with the sidebar's right
    /// edge, view title. Right: folder, sort, view toggle and the search field.
    fn titlebar_ui(&mut self, ui: &mut Ui) -> Option<LibraryAction> {
        let icons = self.icons.as_ref()?;
        let mut action = None;
        let mut sort = self.sort;
        let mut toggle_style = false;

        ui.horizontal(|ui| {
            // Reserve the native traffic-light zone (close/min/zoom, x ≈ 18..78).
            ui.add_space((self.sidebar_width - 36.0).max(TRAFFIC_LIGHTS_WIDTH));
            let toggle_hint = if self.sidebar_open {
                "Hide Sidebar (⌘⌥B)"
            } else {
                "Show Sidebar (⌘⌥B)"
            };
            if Self::toolbar_icon_button(icons, ui, Icon::Sidebar, toggle_hint).clicked() {
                self.sidebar_open = !self.sidebar_open;
            }
            ui.add_space(12.0);
            ui.label(egui::RichText::new(self.source.title()).size(15.0).strong());

            // Right-aligned cluster. In a right-to-left layout the first widget
            // added ends up rightmost: search, view toggle, sort, open file.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::Frame::default()
                    .inner_margin(egui::Margin { left: 10, right: 10, top: 4, bottom: 4 })
                    .corner_radius(14.0)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let search_image = icons
                                .textures
                                .get(&Icon::Search)
                                .map(|texture| {
                                    Image::new(texture)
                                        .fit_to_exact_size(Vec2::splat(TOOLBAR_ICON_SIZE))
                                        .tint(ui.visuals().weak_text_color())
                                })
                                .expect("search icon");
                            ui.add(egui::Button::new(search_image).frame(false));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.search)
                                    .frame(egui::Frame::new())
                                    .hint_text("Search Documents")
                                    .desired_width(180.0),
                            );
                        });
                    });
                ui.add_space(12.0);
                let view_icon = if self.style == ViewStyle::Gallery {
                    Icon::Gallery
                } else {
                    Icon::List
                };
                if Self::toolbar_icon_button(icons, ui, view_icon, "Switch View").clicked() {
                    toggle_style = true;
                }
                ui.add_space(8.0);
                let sort_image = icons
                    .textures
                    .get(&Icon::Sort)
                    .map(|texture| {
                        Image::new(texture)
                            .fit_to_exact_size(Vec2::splat(TOOLBAR_ICON_SIZE))
                            .tint(ui.visuals().text_color())
                    })
                    .expect("sort icon");
                let sort_button = Button::new(sort_image).frame(false);
                egui::menu::MenuButton::from_button(sort_button).ui(ui, |ui| {
                    for option in SortOption::ALL {
                        let label = if sort == option {
                            format!("✓  {}", option.title())
                        } else {
                            format!("   {}", option.title())
                        };
                        if ui.button(label).clicked() {
                            sort = option;
                        }
                    }
                });
                ui.add_space(8.0);
                if Self::toolbar_icon_button(icons, ui, Icon::Folder, "Open File (⌘O)")
                    .clicked()
                {
                    action = Some(LibraryAction::OpenFileDialog);
                }
            });
        });

        self.sort = sort;
        if toggle_style {
            self.style = match self.style {
                ViewStyle::Gallery => ViewStyle::List,
                ViewStyle::List => ViewStyle::Gallery,
            };
        }
        action
    }

    fn toolbar_icon_button(
        icons: &IconSet,
        ui: &mut Ui,
        icon: Icon,
        hover: &str,
    ) -> Response {
        let Some(texture) = icons.textures.get(&icon) else {
            return ui.button(hover);
        };
        let old_hover = ui.visuals().widgets.hovered.weak_bg_fill;
        ui.visuals_mut().widgets.hovered.weak_bg_fill = accent_alpha(38);
        let image = Image::new(texture)
            .fit_to_exact_size(Vec2::splat(TOOLBAR_ICON_SIZE))
            .tint(ui.visuals().text_color());
        let response = ui.add(Button::new(image).frame(false)).on_hover_text(hover);
        ui.visuals_mut().widgets.hovered.weak_bg_fill = old_hover;
        response
    }

    fn browser_ui(&mut self, ui: &mut Ui) -> Option<LibraryAction> {
        let entries = self.visible_entries();
        if entries.is_empty() {
            let message = if !self.search.is_empty() {
                format!("No results for \"{}\"", self.search)
            } else if self.source == LibrarySource::Starred {
                "No starred files".to_owned()
            } else {
                "No Recents".to_owned()
            };
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.35);
                ui.label(egui::RichText::new(message).size(20.0));
            });
            return None;
        }

        let mut action = None;
        crate::scrollbar::ArcScrollArea::vertical()
            .id_salt("library_browser")
            .auto_shrink([false, true])
            .show(ui, |ui| match self.style {
            ViewStyle::Gallery => {
                // Matches old GPUI `crates/shell/src/library.rs`:
                // `p(CONTENT_MARGIN)`, `gap(CARD_GAP)`, 4 equal columns.
                let browser_width = ui.available_width().max(BROWSER_MIN);
                let inner_width = browser_width - 2.0 * CONTENT_MARGIN;
                let gaps = (GRID_COLUMNS as f32 - 1.0) * CARD_GAP;
                let item_w = ((inner_width - gaps) / GRID_COLUMNS as f32).max(72.0);
                let item_h = item_w * (CARD_HEIGHT / CARD_WIDTH + 0.1);
                ui.add_space(CONTENT_MARGIN);
                for (row_index, row) in entries.chunks(GRID_COLUMNS).enumerate() {
                    if row_index > 0 {
                        ui.add_space(CARD_GAP);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(CONTENT_MARGIN);
                        for (index, entry) in row.iter().enumerate() {
                            if index > 0 {
                                ui.add_space(CARD_GAP);
                            }
                            if let Some(selected) =
                                self.gallery_card(ui, entry, item_w, item_h)
                            {
                                action = Some(selected);
                            }
                        }
                        ui.add_space(CONTENT_MARGIN);
                    });
                }
                ui.add_space(CONTENT_MARGIN);
            }
            ViewStyle::List => {
                for entry in &entries {
                    if let Some(selected) = self.list_row(ui, entry) {
                        action = Some(selected);
                    }
                }
            }
        });
        action
    }

    fn gallery_card(
        &mut self,
        ui: &mut Ui,
        entry: &RecentEntry,
        item_w: f32,
        item_h: f32,
    ) -> Option<LibraryAction> {
        let rect = ui.available_rect_before_wrap();
        let card_rect = Rect::from_min_size(rect.min, Vec2::new(item_w, item_h));
        let response = ui.interact(card_rect, Id::unique(IdSalt::new(("library-card", &entry.path))), Sense::click());
        let cover_w = (item_w - 32.0).max(32.0);
        let cover_h = (item_h - 68.0).max(32.0);
        let cover_rect = Rect::from_min_size(
            Pos2::new(card_rect.min.x + 16.0, card_rect.min.y + 10.0),
            Vec2::new(cover_w, cover_h),
        );
        self.paint_cover(ui, entry, cover_rect, ThumbnailKind::Gallery);

        let name = truncate_label(&file_name(entry), item_w - 32.0, 14.0);
        let name_y = cover_rect.max.y + 8.0;
        ui.painter().text(
            Pos2::new(card_rect.min.x + 16.0, name_y),
            egui::Align2::LEFT_TOP,
            name,
            egui::FontId::proportional(14.0),
            ui.visuals().text_color(),
        );
        let metadata = std::fs::metadata(&entry.path).ok();
        let size = format_size(metadata.map(|m| m.len()));
        let meta_y = name_y + 19.0;
        ui.painter().text(
            Pos2::new(card_rect.min.x + 16.0, meta_y),
            egui::Align2::LEFT_TOP,
            format!("1/1   {}", size),
            egui::FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );

        let star_rect = Rect::from_min_size(
            Pos2::new(card_rect.max.x - 30.0, meta_y - 5.0),
            Vec2::splat(20.0),
        );
        if self.star_button(ui, entry, star_rect) {
            return None;
        }
        ui.advance_cursor_after_rect(card_rect);
        if response.clicked() {
            return Some(LibraryAction::OpenPath(entry.path.clone()));
        }
        None
    }

    fn list_row(&mut self, ui: &mut Ui, entry: &RecentEntry) -> Option<LibraryAction> {
        let rect = ui.available_rect_before_wrap();
        let row_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 56.0));
        let response = ui.interact(row_rect, Id::unique(IdSalt::new(("library-list", &entry.path))), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(row_rect, 4.0, accent_alpha(18));
        }
        let cover_rect = Rect::from_min_size(
            Pos2::new(row_rect.min.x + 6.0, row_rect.min.y + 8.0),
            Vec2::new(40.0, 40.0),
        );
        self.paint_cover(ui, entry, cover_rect, ThumbnailKind::List);
        let star_rect = Rect::from_min_size(
            Pos2::new(row_rect.min.x + 52.0, row_rect.min.y + 18.0),
            Vec2::splat(20.0),
        );
        let star_clicked = self.star_button(ui, entry, star_rect);
        let metadata = std::fs::metadata(&entry.path).ok();
        ui.painter().text(
            Pos2::new(row_rect.min.x + 80.0, row_rect.center().y),
            egui::Align2::LEFT_CENTER,
            truncate_label(&file_name(entry), row_rect.width() - 180.0, 13.0),
            egui::FontId::proportional(13.0),
            ui.visuals().text_color(),
        );
        ui.painter().text(
            Pos2::new(row_rect.max.x - 92.0, row_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            "1/1",
            egui::FontId::proportional(12.0),
            ui.visuals().weak_text_color(),
        );
        ui.painter().text(
            Pos2::new(row_rect.max.x - 8.0, row_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            format_size(metadata.map(|m| m.len())),
            egui::FontId::proportional(12.0),
            ui.visuals().weak_text_color(),
        );
        ui.advance_cursor_after_rect(row_rect);
        if response.clicked() && !star_clicked {
            return Some(LibraryAction::OpenPath(entry.path.clone()));
        }
        None
    }

    fn star_button(&mut self, ui: &mut Ui, entry: &RecentEntry, rect: Rect) -> bool {
        let Some(icons) = self.icons.as_ref() else {
            return false;
        };
        let response = ui.interact(rect, Id::unique(IdSalt::new(("library-star", &entry.path))), Sense::click());
        let icon = if entry.starred { Icon::StarFill } else { Icon::Star };
        let color = if entry.starred {
            ui.visuals().widgets.active.text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        IconSet::paint(icons, ui, icon, rect, color);
        if response.clicked() {
            let path = entry.path.clone();
            if let Some(target) = self.entries.iter_mut().find(|candidate| candidate.path == path) {
                target.starred = !target.starred;
                library::set_starred(&path, target.starred);
            }
            return true;
        }
        false
    }

    fn paint_cover(&mut self, ui: &mut Ui, entry: &RecentEntry, rect: Rect, kind: ThumbnailKind) {
        let gallery = kind == ThumbnailKind::Gallery;
        let rounding = if gallery { 5.0 } else { 3.0 };
        // macOS `DocumentCollectionItem` / old GPUI `small_shadow()`: a soft
        // centered 5pt shadow on the rounded gallery cover, not an offset edge.
        if gallery {
            ui.painter().add(small_shadow().as_shape(rect, rounding));
            ui.painter().rect_filled(rect, rounding, Color32::WHITE);
        }

        let missing = std::fs::metadata(&entry.path).is_err();
        if let Some(key) = library::key_for(&entry.path, kind) {
            self.request_thumbnail(&entry.path, kind, key.clone());
            if let Some(texture) = self.thumbnails.get(&key) {
                ui.painter().add(
                    egui::epaint::RectShape::filled(rect, rounding, Color32::WHITE).with_texture(
                        texture.id(),
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    ),
                );
                return;
            }
        }
        if missing {
            let side = if gallery {
                (rect.width() * 0.5).max(24.0)
            } else {
                rect.width()
            };
            let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(side));
            if let Some(texture) = &self.missing_icon {
                ui.painter().image(
                    texture.id(),
                    icon_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    ui.visuals().weak_text_color(),
                );
            }
        }
    }

    fn request_thumbnail(&mut self, path: &std::path::Path, kind: ThumbnailKind, key: ThumbnailKey) {
        if self.thumbnails.contains_key(&key) || !self.thumbnail_pending.insert(key.clone()) {
            return;
        }
        let path = path.to_path_buf();
        let tx = self.thumbnail_tx.clone();
        std::thread::spawn(move || {
            if let Some(image) = library::generate(&path, kind) {
                let _ = tx.send((key, image));
            }
        });
    }

    fn poll_thumbnails(&mut self, ctx: &Context) {
        let mut received = Vec::new();
        while let Ok((key, image)) = self.thumbnail_rx.try_recv() {
            received.push((key, image));
        }
        for (key, image) in received {
            self.thumbnail_pending.remove(&key);
            let color = ColorImage::from_rgba_unmultiplied(
                [image.width as usize, image.height as usize],
                &image.rgba,
            );
            let handle = ctx.load_texture(
                format!("library-thumb-{:?}", key),
                color,
                TextureOptions::LINEAR,
            );
            if self.thumbnails.len() > 200 {
                self.thumbnails.clear();
            }
            self.thumbnails.insert(key, handle);
            ctx.request_repaint();
        }
    }

    fn visible_entries(&self) -> Vec<RecentEntry> {
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                let wanted = match self.source {
                    LibrarySource::Recent => true,
                    LibrarySource::Starred => entry.starred,
                };
                let matches = self.search.is_empty()
                    || entry
                        .path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.to_lowercase().contains(&self.search.to_lowercase())
                        });
                wanted && matches
            })
            .cloned()
            .collect();
        match self.sort {
            SortOption::Name | SortOption::Kind => {
                entries.sort_by(|a, b| a.path.file_name().cmp(&b.path.file_name()))
            }
            SortOption::CreatedDate | SortOption::ModifiedDate => {
                entries.sort_by_key(|a| std::cmp::Reverse(a.last_opened))
            }
            SortOption::Size => entries.sort_by(|a, b| {
                std::fs::metadata(&b.path)
                    .map(|m| m.len())
                    .unwrap_or(0)
                    .cmp(&std::fs::metadata(&a.path).map(|m| m.len()).unwrap_or(0))
            }),
        }
        entries
    }
}

/// Matches old GPUI `small_shadow()` in `crates/shell/src/style.rs`:
/// `hsla(0, 0, 0, 0.15)`, offset `(0, 0)`, `blur_radius: 5`, no spread.
fn small_shadow() -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: [0, 0],
        // egui's margin uses `0.5 * blur`, so 10 gives a 5pt outward penumbra.
        blur: 10,
        spread: 0,
        color: Color32::from_black_alpha(38),
    }
}

fn file_name(entry: &RecentEntry) -> String {
    entry
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled".to_owned())
}

fn format_size(bytes: Option<u64>) -> String {
    match bytes {
        Some(bytes) if bytes >= 1024 * 1024 => format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)),
        Some(bytes) => format!("{} KB", bytes / 1024),
        None => "Unknow size".to_owned(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titlebar_widgets_produce_shapes() {
        let ctx = Context::default();
        let mut state = LibraryState::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            let _ = state.ui(ui);
        });
        println!("=== {} shapes ===", output.shapes.len());
        output.textures_delta.clear();
        for clipped in &output.shapes {
            let shape = &clipped.shape;
            let (kind, rect, text): (String, Rect, String) = match shape {
                egui::Shape::Text(text) => (
                    "text".to_owned(),
                    Rect::from_min_size(text.pos, text.galley.size()),
                    text.galley.text().to_owned(),
                ),
                egui::Shape::Rect(rect) => (
                    format!("rect fill={:?}", rect.fill),
                    rect.rect,
                    String::new(),
                ),
                _ => continue,
            };
            if text.is_empty() {
                println!("{kind:<24} rect={rect:?}");
            } else {
                println!("{kind:<24} rect={rect:?} text={text:?}");
            }
        }
    }
}
