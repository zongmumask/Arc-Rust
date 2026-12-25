#![allow(dead_code)]

use eframe::App;
use egui::{Align2, Color32, FontId, Id, IdSalt, Key, KeyboardShortcut, Modifiers, Pos2, Rect, Sense, Vec2};
use futures::channel::oneshot;
use std::path::{Path, PathBuf};

use arc_pdf_worker::{ActorError, DocumentInfo, PdfiumActor, SaveReport, UndoStatus};
use crate::canvas::ReaderState;
use crate::inspector::{InspectorPanel, InspectorState};
use crate::library::{LibraryAction, LibraryState};
use crate::navigation::NavigationState;
use crate::pdf_toolbar::{self, PdfIcons, PdfToolbarAction, WorkMode};
use crate::workmode_toolbar::{WorkToolbarAction, WorkToolbarState};
use crate::dock_reopen;
use crate::native_glass::NativeSidebarGlass;
use crate::window_chrome::{self, SplitEdge};
use crate::theme::{TITLEBAR_HEIGHT, TRAFFIC_LIGHTS_WIDTH};

const TAB_BAR_HEIGHT: f32 = 34.0;
const TAB_BAR_MARGIN: f32 = 20.0;
const TAB_HEIGHT: f32 = 26.0;
const TAB_GAP: f32 = 3.0;
const TAB_INSET: f32 = 6.0;
const TAB_PAD_X: f32 = 8.0;
const TAB_CHILD_GAP: f32 = 6.0;
const TAB_CLOSE_SIZE: f32 = 18.0;
const TAB_CLOSE_ICON: f32 = 12.0;
const TAB_SPACER_WIDTH: f32 = 18.0;
const TAB_TEXT_SIZE: f32 = 11.0;
const TAB_TITLE_MAX_CHARS: usize = 30;
const TAB_CLOSE_SVG: &[u8] = include_bytes!("../../../assets/svg/tab_close.svg");

pub(crate) const SIDEBAR_MIN: f32 = 180.0;
pub(crate) const SIDEBAR_MAX: f32 = 400.0;

const SPLIT_STORAGE_KEY: &str = "arc_pdf_split_state";

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct SplitState {
    pub open: bool,
    pub width: f32,
    #[serde(skip)]
    pub dragging: bool,
    #[serde(skip)]
    anim: window_chrome::SidebarAnimation,
}

impl Default for SplitState {
    fn default() -> Self {
        Self {
            open: true,
            width: 220.0,
            dragging: false,
            anim: Default::default(),
        }
    }
}

impl SplitState {
    pub fn width(&self) -> f32 {
        if self.open {
            self.width.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
        } else {
            0.0
        }
    }

    pub fn animated_width(&mut self, ctx: &egui::Context) -> f32 {
        if self.dragging {
            self.anim.snap(self.width());
            return self.width();
        }
        self.anim.width(ctx, self.width())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Library,
    Document,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    Save,
    Undo,
    Redo,
    Copy,
    CancelTool,
    CloseTab,
    NextTab,
    PreviousTab,
    FirstPage,
    PreviousPage,
    NextPage,
    LastPage,
    GoBack,
    GoForward,
    Library,
    Settings,
    About,
    ToggleBookmark,
    Quit,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Save => "Save",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Copy => "Copy",
            Self::CancelTool => "Cancel Tool",
            Self::CloseTab => "Close Tab",
            Self::NextTab => "Next Tab",
            Self::PreviousTab => "Previous Tab",
            Self::FirstPage => "First Page",
            Self::PreviousPage => "Previous Page",
            Self::NextPage => "Next Page",
            Self::LastPage => "Last Page",
            Self::GoBack => "Back",
            Self::GoForward => "Forward",
            Self::Library => "Library",
            Self::Settings => "Settings",
            Self::About => "About Arc PDF",
            Self::ToggleBookmark => "Toggle Bookmark",
            Self::Quit => "Quit",
        }
    }
}

#[derive(Clone, Copy)]
struct Binding {
    shortcut: KeyboardShortcut,
    action: Action,
}

struct ActionRegistry {
    bindings: Vec<Binding>,
}

impl ActionRegistry {
    fn new() -> Self {
        let command = Modifiers::COMMAND;
        let bindings = vec![
            Binding { shortcut: KeyboardShortcut::new(command, Key::O), action: Action::Open },
            Binding {
                shortcut: KeyboardShortcut::new(command, Key::B),
                action: Action::ToggleBookmark,
            },
            Binding { shortcut: KeyboardShortcut::new(command, Key::S), action: Action::Save },
            Binding { shortcut: KeyboardShortcut::new(command, Key::C), action: Action::Copy },
            Binding {
                shortcut: KeyboardShortcut::new(command | Modifiers::SHIFT, Key::Z),
                action: Action::Redo,
            },
            Binding { shortcut: KeyboardShortcut::new(command, Key::Z), action: Action::Undo },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::NONE, Key::Escape), action: Action::CancelTool },
            Binding { shortcut: KeyboardShortcut::new(command, Key::W), action: Action::CloseTab },
            Binding { shortcut: KeyboardShortcut::new(command, Key::Tab), action: Action::NextTab },
            Binding {
                shortcut: KeyboardShortcut::new(command | Modifiers::SHIFT, Key::Tab),
                action: Action::PreviousTab,
            },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::ALT, Key::ArrowUp), action: Action::PreviousPage },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::ALT, Key::ArrowDown), action: Action::NextPage },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::NONE, Key::Home), action: Action::FirstPage },
            Binding { shortcut: KeyboardShortcut::new(Modifiers::NONE, Key::End), action: Action::LastPage },
            Binding { shortcut: KeyboardShortcut::new(command, Key::ArrowLeft), action: Action::GoBack },
            Binding { shortcut: KeyboardShortcut::new(command, Key::ArrowRight), action: Action::GoForward },
            Binding { shortcut: KeyboardShortcut::new(command, Key::Comma), action: Action::Settings },
            Binding { shortcut: KeyboardShortcut::new(command, Key::Q), action: Action::Quit },
        ];
        Self { bindings }
    }

    fn consume(&self, ctx: &egui::Context) -> Vec<Action> {
        ctx.input_mut(|input| {
            self.bindings
                .iter()
                .filter_map(|binding| input.consume_shortcut(&binding.shortcut).then_some(binding.action))
                .collect()
        })
    }

    fn menu_label(&self, action: Action, ctx: &egui::Context) -> String {
        let shortcut = self
            .bindings
            .iter()
            .find(|binding| binding.action == action)
            .map(|binding| ctx.format_shortcut(&binding.shortcut));
        match shortcut {
            Some(shortcut) => format!("{}\t{}", action.label(), shortcut),
            None => action.label().to_owned(),
        }
    }
}

enum TabLoadState {
    Loading(oneshot::Receiver<Result<DocumentInfo, ActorError>>),
    Ready,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsSection {
    General,
    AiProvider,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarMode {
    Navigation,
    Ai,
}

struct DocumentTab {
    actor: PdfiumActor,
    path: PathBuf,
    title: String,
    load: TabLoadState,
    reader: Option<ReaderState>,
    sidebar_mode: SidebarMode,
    ai: crate::ai_panel::AiPanelState,
    work_mode: WorkMode,
    pdf_icons: Option<PdfIcons>,
    nav: NavigationState,
    inspector: InspectorState,
    work_toolbar: WorkToolbarState,
    pages: crate::pages_view::PagesViewState,
    text_session: Option<crate::edit_session::TextEditSession>,
    pending_extract: Option<(
        oneshot::Receiver<Result<arc_pdf_model::TextModel, ActorError>>,
        arc_pdf_model::Vec2,
    )>,
    pending_history: Option<oneshot::Receiver<Result<UndoStatus, ActorError>>>,
    pending_save: Option<oneshot::Receiver<Result<SaveReport, ActorError>>>,
    dirty: bool,
    page_history: Vec<(usize, f32)>,
    page_history_index: usize,
}

#[derive(Clone, Debug)]
struct ClosePrompt {
    tabs: Vec<usize>,
    window: bool,
    quit: bool,
}

impl DocumentTab {
    fn new(actor: PdfiumActor, path: PathBuf) -> Self {
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.pdf".to_owned());
        let receiver = actor.open(&path);
        Self {
            actor,
            path,
            title,
            load: TabLoadState::Loading(receiver),
            reader: None,
            sidebar_mode: SidebarMode::Navigation,
            ai: crate::ai_panel::AiPanelState::new(),
            work_mode: WorkMode::Read,
            pdf_icons: None,
            nav: NavigationState::new(),
            inspector: InspectorState::default(),
            work_toolbar: WorkToolbarState::default(),
            pages: crate::pages_view::PagesViewState::default(),
            text_session: None,
            pending_extract: None,
            pending_history: None,
            pending_save: None,
            dirty: false,
            page_history: vec![(0, 0.0)],
            page_history_index: 0,
        }
    }
}

pub struct ArcPdfApp {
    actions: ActionRegistry,
    target_format: egui_wgpu::wgpu::TextureFormat,
    tabs: Vec<DocumentTab>,
    active_tab: Option<usize>,
    library: LibraryState,
    sidebar_glass: NativeSidebarGlass,
    inspector_glass: NativeSidebarGlass,
    show_settings: bool,
    show_about: bool,
    show_batch: bool,
    batch: crate::batch_window::BatchState,
    theme_preference: egui::ThemePreference,
    watermark: crate::watermark::WatermarkState,
    signatures: crate::signature::SignatureLibrary,
    settings_section: SettingsSection,
    tools_popover: bool,
    status: String,
    allow_close: bool,
    pending_close_tab: Option<usize>,
    close_prompt: Option<ClosePrompt>,
    view: View,
    split: SplitState,
}

impl ArcPdfApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_paths: Vec<PathBuf>) -> Self {
        dock_reopen::install(&cc.egui_ctx);
        crate::native_menu::install(&cc.egui_ctx);
        // The old GPUI scroll areas had no edge fade gradients; the custom
        // ArcScrollArea replaces egui's built-in bars entirely.
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.scroll.fade.strength = 0.0;
        });
        for (theme, dark) in [(egui::Theme::Dark, true), (egui::Theme::Light, false)] {
            let mut visuals = if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            };
            visuals.panel_fill = if dark {
                Color32::from_rgb(0x1C, 0x1C, 0x1C)
            } else {
                Color32::WHITE
            };
            visuals.window_fill = visuals.panel_fill;
            visuals.extreme_bg_color = if dark {
                Color32::from_rgb(0x1C, 0x1C, 0x1E)
            } else {
                Color32::from_rgb(0xF7, 0xF7, 0xF7)
            };
            visuals.override_text_color = Some(if dark {
                Color32::from_rgb(0xE7, 0xE7, 0xE7)
            } else {
                Color32::from_rgb(0x1D, 0x1D, 0x1F)
            });
            visuals.weak_text_color = Some(if dark {
                Color32::from_rgb(0x98, 0x98, 0x9D)
            } else {
                Color32::from_rgb(0x6E, 0x6E, 0x73)
            });
            cc.egui_ctx.set_visuals_of(theme, visuals);
        }
        if let Ok(bytes) = std::fs::read("/Library/Fonts/SF-Pro-Text-Semibold.otf") {
            cc.egui_ctx.add_font(egui::FontInsert {
                name: "ArcTitleSemibold".to_owned(),
                data: egui::FontData::from_owned(bytes),
                families: vec![egui::InsertFontFamily {
                    family: egui::FontFamily::Name("ArcTitleSemibold".into()),
                    priority: egui::FontPriority::Highest,
                }],
            });
        }
        // eframe feeds RawInput::system_theme into egui only on the first pass,
        // so ctx.theme() is still the Dark fallback at creation time.
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        let target_format = crate::paint::install(cc);
        let split = cc
            .storage
            .and_then(|storage| eframe::get_value::<SplitState>(storage, SPLIT_STORAGE_KEY))
            .map(|mut split| {
                split.dragging = false;
                split
            })
            .unwrap_or_default();
        let mut app = Self {
            actions: ActionRegistry::new(),
            target_format,
            tabs: Vec::new(),
            active_tab: None,
            library: LibraryState::default(),
            sidebar_glass: NativeSidebarGlass::default(),
            inspector_glass: NativeSidebarGlass::right(),
            show_settings: false,
            show_about: false,
            show_batch: false,
            batch: crate::batch_window::BatchState::default(),
            theme_preference: egui::ThemePreference::System,
            watermark: crate::watermark::WatermarkState::default(),
            signatures: crate::signature::SignatureLibrary::default(),
            settings_section: SettingsSection::General,
            tools_popover: false,
            status: "egui shell ready".to_owned(),
            allow_close: false,
            pending_close_tab: None,
            close_prompt: None,
            view: if initial_paths.is_empty() {
                View::Library
            } else {
                View::Document
            },
            split,
        };
        app.batch.set_executor(|task, paths| {
            crate::batch_runner::run(task, paths)
        });
        for path in initial_paths {
            app.open_document(path);
        }
        app
    }

    fn open_document(&mut self, path: PathBuf) {
        let canonical = canonical_pdf_path(path);
        let Some(path) = canonical else {
            self.status = "Only existing PDF files can be opened".to_owned();
            return;
        };
        log::info!("open_document: path={}", path.display());
        self.persist_reading_position();
        arc_pdf_library::record(&path);
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            self.active_tab = Some(index);
            return;
        }
        let actor = PdfiumActor::spawn_thread();
        self.tabs.push(DocumentTab::new(actor, path));
        self.active_tab = Some(self.tabs.len() - 1);
        self.view = View::Document;
        self.status = "Opening document".to_owned();
    }

    fn open_file_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .pick_file();
        if let Some(path) = picked {
            self.open_document(path);
        }
    }

    fn request_close(&mut self, window: bool, quit: bool, tabs: Vec<usize>, ctx: &egui::Context) {
        let dirty: Vec<usize> = tabs
            .into_iter()
            .filter(|&index| {
                self.tabs.get(index).is_some_and(|tab| {
                    futures::executor::block_on(tab.actor.is_dirty())
                        .unwrap_or(Ok(tab.dirty))
                        .unwrap_or(tab.dirty)
                })
            })
            .collect();
        if dirty.is_empty() {
            self.finish_close(window, &[], quit, ctx);
        } else {
            self.close_prompt = Some(ClosePrompt { tabs: dirty, window, quit });
        }
    }

    fn finish_close(&mut self, window: bool, tabs: &[usize], quit: bool, ctx: &egui::Context) {
        if window {
            self.persist_reading_position();
            self.allow_close = true;
            if quit {
                crate::request_quit();
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            for &index in tabs.iter().rev() {
                self.close_tab(index);
            }
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.active_tab == Some(index) {
            self.persist_reading_position();
        }
        let actor = self.tabs[index].actor.clone();
        if let Some(session) = self.tabs[index].text_session.as_mut() {
            session.end(&actor);
        }
        self.tabs.remove(index);
        self.active_tab = match self.tabs.len() {
            0 => None,
            len if index >= len => Some(len - 1),
            _ => Some(index),
        };
        if self.tabs.is_empty() {
            self.view = View::Library;
            self.status = "Library".to_owned();
        }
    }

    fn close_active_tab(&mut self) {
        if let Some(index) = self.active_tab {
            self.close_tab(index);
        }
    }

    fn select_next_tab(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        let current = self.active_tab.unwrap_or(0);
        self.active_tab = Some((current + 1) % self.tabs.len());
    }

    fn select_previous_tab(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        let current = self.active_tab.unwrap_or(0);
        self.active_tab = Some((current + self.tabs.len() - 1) % self.tabs.len());
    }

    fn poll_tabs(&mut self, ctx: &egui::Context) {
        let mut pending = false;
        let mut status = None;
        let target_format = self.target_format;
        for tab in &mut self.tabs {
            // Runs even when the sidebar is hidden (Pages view), so thumbnail
            // and other async results requested by Pages view are delivered.
            tab.nav.poll(&tab.actor, ctx, tab.reader.as_mut());
            tab.ai.poll(ctx);
            if let Some(page) = tab.ai.pending_go_to_page.take() {
                if let Some(reader) = tab.reader.as_mut() {
                    reader.go_to_page(page);
                }
                status = Some(format!("AI navigated to page {}", page + 1));
            }
            if let Some(markdown) = tab.ai.pending_outline.take() {
                let page = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.current_page())
                    .unwrap_or(0);
                let title = markdown
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("AI Outline")
                    .trim_start_matches('#')
                    .trim()
                    .to_owned();
                let _ = tab
                    .actor
                    .toggle_user_bookmark(page, title, 0.0);
                tab.nav.invalidate_bookmarks();
                status = Some("AI outline inserted as a bookmark".to_owned());
            }
            if let Some((mut receiver, point)) = tab.pending_extract.take() {
                match receiver.try_recv() {
                    Ok(Some(Ok(model))) => {
                        let object_index = model
                            .characters
                            .iter()
                            .find(|character| {
                                character.rect.origin.x <= point.x
                                    && point.x <= character.rect.origin.x + character.rect.size.width
                                    && character.rect.origin.y <= point.y
                                    && point.y <= character.rect.origin.y + character.rect.size.height
                            })
                            .map(|character| character.object_index)
                            .unwrap_or(0);
                        let mut session = crate::edit_session::TextEditSession::new(
                            model,
                            object_index,
                        );
                        session.begin(&tab.actor);
                        tab.text_session = Some(session);
                        status = Some("Text session started".to_owned());
                    }
                    Ok(Some(Err(error))) => status = Some(format!("Extract text failed: {error}")),
                    Ok(None) => tab.pending_extract = Some((receiver, point)),
                    Err(_) => {}
                }
            }
            if let Some(mut rx) = tab.pending_history.take() {
                match rx.try_recv() {
                    Ok(Some(Ok(history))) => {
                        if let Some(reader) = tab.reader.as_mut() {
                            reader.apply_edit_generation(history.generation);
                            reader.refresh_annotations(&tab.actor);
                        }
                        tab.dirty = true;
                        status = Some(if history.applied {
                            "Undo/Redo applied".to_owned()
                        } else {
                            "Nothing to undo/redo".to_owned()
                        });
                        ctx.request_repaint();
                    }
                    Ok(Some(Err(error))) => status = Some(format!("History failed: {error}")),
                    Ok(None) => tab.pending_history = Some(rx),
                    Err(_) => {}
                }
            }
            if let Some(mut rx) = tab.pending_save.take() {
                match rx.try_recv() {
                    Ok(Some(Ok(report))) => {
                        if let Some(reader) = tab.reader.as_mut() {
                            reader.apply_edit_generation(report.outcome.generation);
                            reader.refresh_annotations(&tab.actor);
                        }
                        tab.dirty = false;
                        status = Some("Saved document".to_owned());
                        ctx.request_repaint();
                    }
                    Ok(Some(Err(error))) => status = Some(format!("Save failed: {error}")),
                    Ok(None) => tab.pending_save = Some(rx),
                    Err(_) => {}
                }
            }
            if let Some(change) = tab.inspector.pending_format.take() {
                if let Some(session) = tab.text_session.as_mut() {
                    if session.apply(change) {
                        session.preview(&tab.actor);
                    }
                }
            }
            if let Some(action) = tab.inspector.pending_object_action.take() {
                let url = tab.inspector.link_url.clone();
                let page = tab.inspector.link_page.parse::<usize>().unwrap_or(0);
                if let Some(reader) = tab.reader.as_mut() {
                    reader.objects.set_link_target(url, page);
                    reader.objects.pending_action = Some(action);
                }
            }
            if let Some(session) = tab.text_session.as_mut() {
                if let Some(message) = session.poll(ctx) {
                    status = Some(message);
                }
                if let Some(generation) = session.last_generation {
                    if let Some(reader) = tab.reader.as_mut() {
                        reader.apply_edit_generation(generation);
                    }
                    session.last_generation = None;
                }
            }
            if let Some(message) =
                tab.pages
                    .poll_tasks(ctx, &tab.actor, &mut tab.reader, &mut tab.nav)
            {
                status = Some(message);
            }
            if let Some(reader) = tab.reader.as_ref() {
                let selected = reader.overlays.selected_annotation();
                if tab.nav.annotation_selected() != selected {
                    tab.nav.set_annotation_selected(selected);
                }
            }
            if tab.reader.as_ref().is_some_and(|reader| reader.annotations_changed) {
                tab.nav.invalidate_annotations();
                if let Some(reader) = tab.reader.as_mut() {
                    reader.annotations_changed = false;
                }
            }
            let mut ready_info = None;
            let mut failure = None;
            if let TabLoadState::Loading(receiver) = &mut tab.load {
                match receiver.try_recv() {
                    Ok(Some(Ok(info))) => ready_info = Some(info),
                    Ok(Some(Err(error))) => failure = Some(error.to_string()),
                    Ok(None) => pending = true,
                    Err(cancelled) => failure = Some(format!("open cancelled: {cancelled}")),
                }
            }
            if let Some(info) = ready_info {
                log::info!(
                    "document ready: title={} pages={} page_sizes={:?}",
                    tab.title,
                    info.page_count,
                    info.page_sizes.first()
                );
                tab.nav.set_document(info.page_count, info.page_sizes.clone(), info.generation.0);
                let mut reader = ReaderState::new(info, &tab.actor, target_format);
                if let Some((page, offset)) = arc_pdf_library::reading_position(&tab.path) {
                    reader.restore_reading_position(page, offset);
                    arc_pdf_library::touch_last_opened_at(&tab.path);
                }
                tab.reader = Some(reader);
                tab.load = TabLoadState::Ready;
                status = Some(format!("Loaded {}", tab.title));
            } else if let Some(error) = failure {
                tab.load = TabLoadState::Failed(error);
                status = Some(format!("Failed to open {}", tab.title));
            }
        }
        if let Some(message) = status {
            self.status = message;
        }
        if let Some(index) = self.active_tab {
            if let Some(message) = self.tabs[index]
                .reader
                .as_ref()
                .and_then(|reader| reader.last_status.clone())
            {
                self.status = message;
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader.last_status = None;
                }
            }
        }
        if pending {
            ctx.request_repaint();
        }
    }

    fn go_to_page(&mut self, index: usize, page: usize, record: bool) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let count = tab.reader.as_ref().map(|reader| reader.page_count()).unwrap_or(0);
        if count == 0 {
            return;
        }
        let page = page.min(count - 1);
        if record {
            tab.page_history.truncate(tab.page_history_index + 1);
            if tab.page_history.last().map(|entry| entry.0) != Some(page) {
                tab.page_history.push((page, 0.0));
            }
            tab.page_history_index = tab.page_history.len().saturating_sub(1);
        }
        if let Some(reader) = tab.reader.as_mut() {
            reader.go_to_page(page);
        }
    }

    fn perform_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Open => self.open_file_dialog(),
            Action::CloseTab => self.close_active_tab(),
            Action::NextTab => self.select_next_tab(),
            Action::PreviousTab => self.select_previous_tab(),
            Action::Library => {
                self.persist_reading_position();
                self.view = View::Library;
                self.status = "Library".to_owned();
            }
            Action::Settings => self.show_settings = !self.show_settings,
            Action::About => self.show_about = !self.show_about,
            Action::CancelTool => {
                if let Some(index) = self.active_tab {
                    let tab = &mut self.tabs[index];
                    if tab.work_mode == WorkMode::Pages {
                        tab.pages.request_dismiss();
                        tab.work_mode = WorkMode::Read;
                    }
                }
            }
            Action::Copy => {
                let copied = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .and_then(|tab| tab.reader.as_ref())
                    .is_some_and(|reader| reader.copy_selection(ctx));
                self.status = if copied {
                    "Copied selection".to_owned()
                } else {
                    "No selection to copy".to_owned()
                };
            }
            Action::Save => {
                let path = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .map(|tab| tab.path.clone());
                if let (Some(index), Some(path)) = (self.active_tab, path) {
                    let actor = self.tabs[index].actor.clone();
                    if let Some(session) = self.tabs[index].text_session.as_mut() {
                        session.save(&actor, &path);
                        self.status = "Saving…".to_owned();
                    } else {
                        self.tabs[index].pending_save = Some(actor.save(&path, Vec::new()));
                        self.status = "Saving…".to_owned();
                    }
                }
            }
            Action::Undo => {
                if let Some(index) = self.active_tab {
                    let actor = self.tabs[index].actor.clone();
                    if let Some(session) = self.tabs[index].text_session.as_mut() {
                        session.undo(&actor);
                    } else {
                        self.tabs[index].pending_history = Some(actor.undo());
                    }
                    self.status = "Undo…".to_owned();
                }
            }
            Action::Redo => {
                if let Some(index) = self.active_tab {
                    let actor = self.tabs[index].actor.clone();
                    if let Some(session) = self.tabs[index].text_session.as_mut() {
                        session.redo(&actor);
                    } else {
                        self.tabs[index].pending_history = Some(actor.redo());
                    }
                    self.status = "Redo…".to_owned();
                }
            }
            Action::ToggleBookmark => {
                if let Some(index) = self.active_tab {
                    let (page, top_y) = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| {
                            let page = reader.current_page();
                            (
                                page,
                                reader
                                    .page_size(page)
                                    .map(|size| size.height)
                                    .unwrap_or(-1.0),
                            )
                        })
                        .unwrap_or((0, -1.0));
                    let title = format!("Page {}", page + 1);
                    let _ = self.tabs[index]
                        .actor
                        .toggle_user_bookmark(page, title, top_y);
                    self.tabs[index].nav.invalidate_bookmarks();
                }
            }
            Action::FirstPage | Action::PreviousPage | Action::NextPage | Action::LastPage
            | Action::GoBack | Action::GoForward => {
                if let Some(index) = self.active_tab {
                    let (current, count) = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| (reader.current_page(), reader.page_count()))
                        .unwrap_or((0, 0));
                    if count == 0 {
                        return;
                    }
                    match action {
                        Action::FirstPage => self.go_to_page(index, 0, true),
                        Action::PreviousPage => self.go_to_page(index, current.saturating_sub(1), true),
                        Action::NextPage => self.go_to_page(index, current + 1, true),
                        Action::LastPage => self.go_to_page(index, count - 1, true),
                        Action::GoBack => {
                            let tab = &mut self.tabs[index];
                            if tab.page_history_index > 0 {
                                tab.page_history_index -= 1;
                                let (target, offset) = tab.page_history[tab.page_history_index];
                                if let Some(reader) = tab.reader.as_mut() {
                                    reader.go_to_page_with_offset(target, offset);
                                }
                            }
                        }
                        Action::GoForward => {
                            let tab = &mut self.tabs[index];
                            if tab.page_history_index + 1 < tab.page_history.len() {
                                tab.page_history_index += 1;
                                let (target, offset) = tab.page_history[tab.page_history_index];
                                if let Some(reader) = tab.reader.as_mut() {
                                    reader.go_to_page_with_offset(target, offset);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Action::Quit => {
                let indices = (0..self.tabs.len()).collect();
                self.request_close(true, true, indices, ctx);
            }
        }
    }

    fn handle_overlay_action(&mut self, action: crate::overlays::OverlayAction, index: usize) {
        use crate::overlays::OverlayAction;
        let text = self.tabs[index]
            .reader
            .as_ref()
            .and_then(|reader| {
                reader
                    .selected_text()
                    .filter(|text| !text.is_empty())
                    .or_else(|| {
                        let contents = reader.overlays.annotation_contents();
                        (!contents.is_empty()).then_some(contents)
                    })
            })
            .unwrap_or_default();
        let path = self.tabs[index].path.clone();
        match action {
            OverlayAction::Lookup | OverlayAction::Translate | OverlayAction::WebSearch => {
                let encoded = urlencode(&text);
                let url = match action {
                    OverlayAction::Lookup => format!("https://www.dictionary.com/browse/{encoded}"),
                    OverlayAction::Translate => {
                        format!("https://translate.google.com/?text={encoded}")
                    }
                    _ => format!("https://www.google.com/search?q={encoded}"),
                };
                let _ = std::process::Command::new("open").arg(url).status();
            }
            OverlayAction::Copy => {
                self.status = if text.is_empty() {
                    "No selection to copy".to_owned()
                } else {
                    let ctx = egui::Context::default();
                    ctx.copy_text(text);
                    "Copied selection".to_owned()
                };
            }
            OverlayAction::FitPage => {
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader.set_zoom_mode(crate::canvas::ZoomMode::FitPage);
                }
            }
            OverlayAction::FitWidth => {
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader.set_zoom_mode(crate::canvas::ZoomMode::FitWidth);
                }
            }
            OverlayAction::Print => {
                let _ = std::process::Command::new("open").arg("-a").arg("Preview").arg(&path).status();
                self.status = "Opened in Preview for printing".to_owned();
            }
            OverlayAction::ShowInFinder => {
                let _ = std::process::Command::new("open").arg("-R").arg(&path).status();
            }
            OverlayAction::Share => {
                let _ = std::process::Command::new("open").arg("-a").arg("Mail").arg(&path).status();
                self.status = "Opened in Mail for sharing".to_owned();
            }
            OverlayAction::SinglePage => {
                self.status = "Single page continuous".to_owned();
            }
            OverlayAction::OpenUri(url) => {
                let _ = std::process::Command::new("open").arg(&url).status();
            }
            OverlayAction::GoToDestination { page, y } => {
                let tab = &mut self.tabs[index];
                let Some(reader) = tab.reader.as_mut() else {
                    return;
                };
                let count = reader.page_count();
                if count == 0 {
                    return;
                }
                let page = page.min(count - 1);
                // Link destinations carry PDF bottom-left y; the reader scroll
                // offset is measured from the page top (macOS DocumentView.go).
                let page_height = reader
                    .page_size(page)
                    .map(|size| size.height)
                    .unwrap_or(792.0);
                let top_offset = (page_height - y).max(0.0);
                let source = reader.current_page();
                let source_offset = reader.reading_position().1;
                tab.page_history.truncate(tab.page_history_index + 1);
                if tab.page_history.last().map(|entry| entry.0) != Some(source) {
                    tab.page_history.push((source, source_offset));
                }
                tab.page_history
                    .push((page, top_offset));
                tab.page_history_index = tab.page_history.len().saturating_sub(1);
                reader.go_to_page_with_offset(page, top_offset);
            }
        }
    }

    fn handle_menu_action(&mut self, action: crate::native_menu::MenuAction, ctx: &egui::Context) {
        use crate::workmode_toolbar::{EditTool, MarkupTool, ToolsTool, WorkToolbarAction};
        use crate::native_menu::MenuAction;
        match action {
            MenuAction::About => self.show_about = true,
            MenuAction::Preferences => self.show_settings = true,
            MenuAction::HideApp => ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)),
            MenuAction::HideOthers | MenuAction::ShowAll => {}
            MenuAction::Quit => {
                let indices = (0..self.tabs.len()).collect();
                self.request_close(true, true, indices, ctx);
            }
            MenuAction::NewTab | MenuAction::Open => self.open_file_dialog(),
            MenuAction::CloseTab => self.close_active_tab(),
            MenuAction::OpenRecent(index) => {
                let recents = arc_pdf_library::load();
                if let Some(entry) = recents.get(index) {
                    self.open_document(entry.path.clone());
                }
            }
            MenuAction::ClearRecent => arc_pdf_library::clear(),
            MenuAction::Save => self.perform_action(Action::Save, ctx),
            MenuAction::SaveAs => {
                let title = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .map(|tab| tab.title.clone())
                    .unwrap_or_else(|| "document.pdf".to_owned());
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(&title)
                    .add_filter("PDF", &["pdf"])
                    .save_file()
                {
                    if let Some(index) = self.active_tab {
                        self.tabs[index].pending_save = Some(self.tabs[index].actor.save(&path, Vec::new()));
                        self.status = "Saving…".to_owned();
                    }
                }
            }
            MenuAction::Print => {
                if let Some(index) = self.active_tab {
                    let path = self.tabs[index].path.clone();
                    let _ = std::process::Command::new("open").arg("-a").arg("Preview").arg(path).status();
                    self.status = "Opened in Preview for printing".to_owned();
                }
            }
            MenuAction::Find => {
                if let Some(index) = self.active_tab {
                    self.split.open = true;
                    self.tabs[index].sidebar_mode = SidebarMode::Navigation;
                    self.tabs[index].nav.select_search_panel();
                }
            }
            MenuAction::Undo => self.perform_action(Action::Undo, ctx),
            MenuAction::Redo => self.perform_action(Action::Redo, ctx),
            MenuAction::Copy => self.perform_action(Action::Copy, ctx),
            MenuAction::Cut => {
                let copied = self
                    .active_tab
                    .and_then(|index| self.tabs.get(index))
                    .and_then(|tab| tab.reader.as_ref())
                    .is_some_and(|reader| reader.copy_selection(ctx));
                self.status = if copied {
                    "Cut selection (use Undo to restore)".to_owned()
                } else {
                    "No selection to cut".to_owned()
                };
            }
            MenuAction::Paste | MenuAction::Delete | MenuAction::SelectAll => {
                self.status = format!("{} is handled by the focused text field", action.label())
            }
            MenuAction::AddBookmark => self.perform_action(Action::ToggleBookmark, ctx),
            MenuAction::AddOutlineItem => {
                if let Some(index) = self.active_tab {
                    let page = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| reader.current_page())
                        .unwrap_or(0);
                    let title = format!("Outline {}", page + 1);
                    let _ = self.tabs[index]
                        .actor
                        .toggle_user_bookmark(page, title, 0.0);
                    self.tabs[index].nav.invalidate_bookmarks();
                    self.status = "Outline item added as a bookmark".to_owned();
                }
            }
            MenuAction::LabelCover | MenuAction::LabelArabic | MenuAction::LabelRoman => {
                self.status = "Page labels require a PDF label dictionary in this build".to_owned()
            }
            MenuAction::SinglePageContinuous => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.set_zoom_mode(crate::canvas::ZoomMode::FitWidth);
                    }
                }
            }
            MenuAction::TwoPagesContinuous => {
                self.status = "Continuous two-page layout is not available in this build".to_owned()
            }
            MenuAction::ZoomIn => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.zoom_in();
                    }
                }
            }
            MenuAction::ZoomOut => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.zoom_out();
                    }
                }
            }
            MenuAction::FitWidth => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.set_zoom_mode(crate::canvas::ZoomMode::FitWidth);
                    }
                }
            }
            MenuAction::FitPage => {
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.set_zoom_mode(crate::canvas::ZoomMode::FitPage);
                    }
                }
            }
            MenuAction::Day => {
                self.theme_preference = egui::ThemePreference::Light;
                ctx.set_theme(self.theme_preference);
            }
            MenuAction::Night => {
                self.theme_preference = egui::ThemePreference::Dark;
                ctx.set_theme(self.theme_preference);
            }
            MenuAction::BatchProcessing => {
                self.batch.present(None, Vec::new());
                self.show_batch = true;
            }
            MenuAction::Ocr => {
                self.batch
                    .present(Some(crate::batch_window::BatchTask::Ocr), Vec::new());
                self.show_batch = true;
            }
            MenuAction::Merge => {
                self.batch
                    .present(Some(crate::batch_window::BatchTask::Merge), Vec::new());
                self.show_batch = true;
            }
            MenuAction::EditMode => {
                self.handle_pdf_toolbar_action(PdfToolbarAction::SetWorkMode(WorkMode::Edit), ctx);
                self.handle_work_toolbar_action(WorkToolbarAction::Edit(EditTool::Select));
            }
            MenuAction::PagesView => {
                self.handle_pdf_toolbar_action(PdfToolbarAction::SetWorkMode(WorkMode::Pages), ctx);
            }
            MenuAction::Export => {
                self.handle_work_toolbar_action(WorkToolbarAction::Tools(ToolsTool::Export));
            }
            MenuAction::MarkupHighlight
            | MenuAction::MarkupUnderline
            | MenuAction::MarkupStrikeout
            | MenuAction::MarkupNote => {
                self.handle_pdf_toolbar_action(PdfToolbarAction::SetWorkMode(WorkMode::Markup), ctx);
                let tool = match action {
                    MenuAction::MarkupHighlight => MarkupTool::Highlight,
                    MenuAction::MarkupUnderline => MarkupTool::Underline,
                    MenuAction::MarkupStrikeout => MarkupTool::Strikeout,
                    _ => MarkupTool::Note,
                };
                self.handle_work_toolbar_action(WorkToolbarAction::Markup(tool));
            }
            MenuAction::PreviousPage => self.perform_action(Action::PreviousPage, ctx),
            MenuAction::NextPage => self.perform_action(Action::NextPage, ctx),
            MenuAction::FirstPage => self.perform_action(Action::FirstPage, ctx),
            MenuAction::LastPage => self.perform_action(Action::LastPage, ctx),
            MenuAction::ScrollUp => {
                if let Some(index) = self.active_tab {
                    let current = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| reader.current_page())
                        .unwrap_or(0);
                    self.go_to_page(index, current.saturating_sub(1), false);
                }
            }
            MenuAction::ScrollDown => {
                if let Some(index) = self.active_tab {
                    let current = self.tabs[index]
                        .reader
                        .as_ref()
                        .map(|reader| reader.current_page())
                        .unwrap_or(0);
                    self.go_to_page(index, current + 1, false);
                }
            }
            MenuAction::GoBack => self.perform_action(Action::GoBack, ctx),
            MenuAction::GoForward => self.perform_action(Action::GoForward, ctx),
            MenuAction::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            MenuAction::ZoomWindow => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
            MenuAction::MainWindow | MenuAction::BringAllToFront => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
            MenuAction::Help => self.show_about = true,
        }
    }

    fn tab_title_text(
        ui: &egui::Ui,
        title: &str,
        max_width: f32,
        font_id: &FontId,
        color: Color32,
    ) -> String {
        let chars: Vec<char> = title.chars().collect();
        let mut text = if chars.len() > TAB_TITLE_MAX_CHARS {
            let keep = TAB_TITLE_MAX_CHARS - 1;
            let left = keep / 2;
            let right = keep - left;
            format!(
                "{}…{}",
                chars[..left].iter().collect::<String>(),
                chars[chars.len() - right..].iter().collect::<String>()
            )
        } else {
            title.to_owned()
        };
        while ui
            .painter()
            .layout_no_wrap(text.clone(), font_id.clone(), color)
            .size()
            .x
            > max_width
        {
            let len = text.chars().count();
            if len <= 1 {
                return "…".to_owned();
            }
            text = format!("{}…", text.chars().take(len - 1).collect::<String>());
        }
        text
    }

    fn tab_strip(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if self.tabs.is_empty() {
            return;
        }
        let dark = ui.visuals().dark_mode;
        let (bar_bg, tab_bg, active_text, muted, hover_bg) = if dark {
            (
                Color32::from_rgb(0x2C, 0x2E, 0x2D),
                Color32::from_rgb(0x45, 0x49, 0x47),
                Color32::from_rgb(0xF2, 0xF3, 0xF2),
                Color32::from_rgb(0xA8, 0xAB, 0xAA),
                Color32::from_rgb(0x3A, 0x3D, 0x3B),
            )
        } else {
            (
                Color32::from_rgb(0xE4, 0xE5, 0xE6),
                Color32::from_rgb(0xFF, 0xFF, 0xFF),
                Color32::from_rgb(0x1D, 0x1D, 0x1F),
                Color32::from_rgb(0x6E, 0x6E, 0x73),
                Color32::from_rgb(0xF3, 0xF3, 0xF4),
            )
        };

        let bar_rect = rect.shrink2(Vec2::new(TAB_BAR_MARGIN, 0.0));
        ui.painter().rect_filled(bar_rect, 16.0, bar_bg);

        let count = self.tabs.len();
        let inner = bar_rect.shrink2(Vec2::new(TAB_INSET, 0.0));
        let tab_width = (inner.width() - (count - 1) as f32 * TAB_GAP) / count as f32;
        let tab_top = bar_rect.center().y - TAB_HEIGHT * 0.5;
        let close_icon =
            crate::icons::white_icon(ui.ctx(), TAB_CLOSE_SVG, "pdf_tab_close", TAB_CLOSE_ICON);
        let font_id = FontId::proportional(TAB_TEXT_SIZE);

        let mut activate = None;
        let mut close = None;

        for index in 0..count {
            let selected = self.active_tab == Some(index);
            let tab_rect = Rect::from_min_size(
                Pos2::new(inner.min.x + index as f32 * (tab_width + TAB_GAP), tab_top),
                Vec2::new(tab_width, TAB_HEIGHT),
            );
            let tab_response = ui.interact(
                tab_rect,
                Id::unique(IdSalt::new(("pdf-document-tab", index))),
                Sense::click(),
            );
            if tab_response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let fill = if selected {
                tab_bg
            } else if tab_response.hovered() {
                hover_bg
            } else {
                bar_bg
            };
            ui.painter().rect_filled(tab_rect, 13.0, fill);

            let text_color = if selected { active_text } else { muted };

            let close_rect = Rect::from_min_size(
                Pos2::new(
                    tab_rect.min.x + TAB_PAD_X,
                    tab_rect.center().y - TAB_CLOSE_SIZE * 0.5,
                ),
                Vec2::new(TAB_CLOSE_SIZE, TAB_CLOSE_SIZE),
            );
            let close_response = ui.interact(
                close_rect,
                Id::unique(IdSalt::new(("pdf-document-tab-close", index))),
                Sense::click(),
            );
            if close_response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if let Some(texture) = &close_icon {
                let icon_rect =
                    Rect::from_center_size(close_rect.center(), Vec2::splat(TAB_CLOSE_ICON));
                ui.painter().image(
                    texture.id(),
                    icon_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    text_color,
                );
            }
            if close_response.clicked() {
                close = Some(index);
                continue;
            }

            let title_left = close_rect.max.x + TAB_CHILD_GAP;
            let title_right = tab_rect.max.x - TAB_PAD_X - TAB_SPACER_WIDTH;
            let title_width = (title_right - title_left).max(0.0);
            let title =
                Self::tab_title_text(ui, &self.tabs[index].title, title_width, &font_id, text_color);
            ui.painter().text(
                Pos2::new(title_left + title_width * 0.5, tab_rect.center().y),
                Align2::CENTER_CENTER,
                title,
                font_id.clone(),
                text_color,
            );

            if tab_response.clicked() {
                activate = Some(index);
            }
        }

        if let Some(index) = activate {
            self.active_tab = Some(index);
        }
        if let Some(index) = close {
            self.pending_close_tab = Some(index);
        }
    }

    fn aux_windows(&mut self, ctx: &egui::Context) {
        if let Some(prompt) = self.close_prompt.clone() {
            let mut open = true;
            egui::Window::new("Unsaved Changes")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    let names = prompt
                        .tabs
                        .iter()
                        .filter_map(|&index| self.tabs.get(index).map(|tab| tab.title.clone()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.label(format!("Save changes to {names} before closing?"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            let mut ok = true;
                            for &index in &prompt.tabs {
                                if let Some(tab) = self.tabs.get(index) {
                                    let path = tab.path.clone();
                                    let rx = tab.actor.save(&path, Vec::new());
                                    match futures::executor::block_on(rx) {
                                        Ok(Ok(report)) => {
                                            let actor = self.tabs[index].actor.clone();
                                            if let Some(reader) = self.tabs[index].reader.as_mut() {
                                                reader.apply_edit_generation(report.outcome.generation);
                                                reader.refresh_annotations(&actor);
                                            }
                                            self.tabs[index].dirty = false;
                                        }
                                        Ok(Err(error)) => {
                                            self.status = format!("Save failed: {error}");
                                            ok = false;
                                        }
                                        Err(_) => {
                                            self.status = "Save failed".to_owned();
                                            ok = false;
                                        }
                                    }
                                }
                            }
                            if ok {
                                self.close_prompt = None;
                                self.finish_close(prompt.window, &prompt.tabs, prompt.quit, ctx);
                            }
                        }
                        if ui.button("Don't Save").clicked() {
                            self.close_prompt = None;
                            self.finish_close(prompt.window, &prompt.tabs, prompt.quit, ctx);
                        }
                        if ui.button("Cancel").clicked() {
                            self.close_prompt = None;
                        }
                    });
                });
            if !open {
                self.close_prompt = None;
            }
        }
        if self.show_settings {
            let mut open = self.show_settings;
            egui::Window::new("Settings")
                .open(&mut open)
                .default_size([640.0, 380.0])
                .show(ctx, |ui| {
                    let mut section = self.settings_section;
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::Vec2::new(150.0, ui.available_height()),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                if ui.selectable_label(
                                    section == SettingsSection::General,
                                    crate::i18n::tr("settings.section.general").as_ref(),
                                ).clicked() {
                                    section = SettingsSection::General;
                                }
                                if ui.selectable_label(
                                    section == SettingsSection::AiProvider,
                                    "AI Provider",
                                ).clicked() {
                                    section = SettingsSection::AiProvider;
                                }
                            },
                        );
                        ui.separator();
                        ui.vertical(|ui| {
                    match section {
                        SettingsSection::General => {
                            ui.heading("General");
                            let previous_theme = self.theme_preference;
                            ui.horizontal(|ui| {
                                ui.radio_value(
                                    &mut self.theme_preference,
                                    egui::ThemePreference::System,
                                    "System",
                                );
                                ui.radio_value(
                                    &mut self.theme_preference,
                                    egui::ThemePreference::Light,
                                    "Light",
                                );
                                ui.radio_value(
                                    &mut self.theme_preference,
                                    egui::ThemePreference::Dark,
                                    "Dark",
                                );
                            });
                            if self.theme_preference != previous_theme {
                                ctx.set_theme(self.theme_preference);
                            }
                        }
                        SettingsSection::AiProvider => {
                            ui.heading("AI Provider");
                            let mut settings = crate::ai_settings::ai_settings();
                    let original = settings.clone();
                    let provider_names = ["openai", "anthropic", "google", "deepseek", "glm", "grok"];
                    let mut provider_index = provider_names
                        .iter()
                        .position(|name| *name == settings.provider)
                        .unwrap_or(0);
                    egui::ComboBox::from_label("Provider")
                        .selected_text(settings.provider.clone())
                        .show_index(ui, &mut provider_index, provider_names.len(), |index| {
                            provider_names[index].to_owned()
                        });
                    let selected_provider = provider_names[provider_index];
                    if settings.provider != selected_provider {
                        settings.provider = selected_provider.to_owned();
                    }
                    let mut api_key = settings
                        .api_keys
                        .get(selected_provider)
                        .cloned()
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.label("API key");
                        ui.add(
                            egui::TextEdit::singleline(&mut api_key)
                                .password(true)
                                .desired_width(260.0),
                        );
                    });
                    settings
                        .api_keys
                        .insert(selected_provider.to_owned(), api_key);
                    let mut language = settings.response_language.clone();
                    ui.horizontal(|ui| {
                        ui.label("Response language");
                        ui.add(egui::TextEdit::singleline(&mut language).desired_width(120.0));
                    });
                    settings.response_language = language;
                            if settings.provider != original.provider
                                || settings.api_keys != original.api_keys
                                || settings.response_language != original.response_language
                            {
                                crate::ai_settings::set_ai_settings(settings);
                            }
                        }
                    }
                        });
                    });
                    self.settings_section = section;
                });
            self.show_settings = open;
        }
        if self.show_about {
            let mut open = self.show_about;
            egui::Window::new("About Arc PDF")
                .open(&mut open)
                .default_size([420.0, 220.0])
                .show(ctx, |ui| {
                    ui.heading("Arc PDF");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label("PDF reader and editor built with egui / eframe / egui-wgpu.");
                });
            self.show_about = open;
        }
        if self.tools_popover {
            use crate::workmode_toolbar::ToolsTool;
            let mut open = true;
            let mut action = None;
            egui::Window::new("Tools")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_size([320.0, 240.0])
                .show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Batch Processing").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Batch));
                        }
                        if ui.button("OCR").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Ocr));
                        }
                        if ui.button("Merge").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Combine));
                        }
                        if ui.button("Watermark").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Watermark));
                        }
                        if ui.button("Export").clicked() {
                            action = Some(WorkToolbarAction::Tools(ToolsTool::Export));
                        }
                    });
                });
            if !open {
                self.tools_popover = false;
            }
            if let Some(action) = action {
                self.tools_popover = false;
                self.handle_work_toolbar_action(action);
            }
        }
        if self.watermark.active {
            let mut active = true;
            let title = "Watermark".to_owned();
            let page_sizes = self
                .active_tab
                .and_then(|index| self.tabs.get(index))
                .and_then(|tab| tab.reader.as_ref())
                .map(|reader| (0..reader.page_count()).filter_map(|page| reader.page_size(page)).collect::<Vec<_>>())
                .unwrap_or_default();
            let apply = egui::Window::new(title)
                .open(&mut active)
                .default_size([900.0, 600.0])
                .show(ctx, |ui| self.watermark.ui(ui, &page_sizes))
                .and_then(|response| response.inner)
                .unwrap_or(false);
            if apply {
                if let Some(index) = self.active_tab {
                    self.watermark.apply(&self.tabs[index].actor);
                }
            }
            if !active {
                self.watermark.close();
            }
        }
        let mut signature_index = None;
        self.signatures.ui(ctx, |name, bytes| {
            signature_index = Some((name.to_owned(), bytes.to_vec()));
        });
        if let Some((name, bytes)) = signature_index {
            if let Some(index) = self.active_tab {
                let tab = &mut self.tabs[index];
                if let Some(reader) = tab.reader.as_mut() {
                    let page = reader.current_page();
                    let point = arc_pdf_model::Vec2::new(72.0, 72.0);
                    reader.place_signature(&tab.actor, page, point, name, bytes);
                }
            }
        }
        if self.show_batch {
            let mut open = self.show_batch;
            let title = self.batch.title();
            egui::Window::new(title)
                .open(&mut open)
                .default_size([940.0, 620.0])
                .show(ctx, |ui| self.batch.ui(ui));
            self.show_batch = open;
        }
    }

    fn handle_pdf_toolbar_action(&mut self, action: PdfToolbarAction, ctx: &egui::Context) {
        match action {
            PdfToolbarAction::Home => {
                self.perform_action(Action::Library, ctx);
            }
            PdfToolbarAction::ToggleSidebar => {
                self.split.open = !self.split.open;
            }
            PdfToolbarAction::ToggleAi => {
                let Some(index) = self.active_tab else {
                    return;
                };
                let tab = &mut self.tabs[index];
                if self.split.open && tab.sidebar_mode == SidebarMode::Ai {
                    self.split.open = false;
                    return;
                }
                tab.sidebar_mode = SidebarMode::Ai;
                self.split.open = true;
                let title = tab.title.clone();
                let page_count = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.page_count())
                    .unwrap_or(0);
                let current_page = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.current_page() + 1)
                    .unwrap_or(1);
                let selected_text = tab
                    .reader
                    .as_ref()
                    .and_then(|reader| reader.selected_text());
                let page_texts = tab.ai.page_texts();
                let annotations = tab.nav.annotations_text();
                let bookmarks = tab.nav.bookmarks_text();
                let document_id = tab.path.to_string_lossy().to_string();
                tab.ai.set_host(crate::ai_panel::AiHostSnapshot {
                    title,
                    page_count,
                    current_page,
                    selected_text,
                    page_texts,
                    annotations,
                    bookmarks,
                });
                tab.ai.set_document(document_id, ctx);
                tab.ai.prefetch_page_texts(&tab.actor, page_count);
                if self.split.width < 300.0 {
                    self.split.width = 300.0;
                }
                self.split.open = true;
            }
            PdfToolbarAction::SetWorkMode(requested) => {
                if let Some(index) = self.active_tab {
                    if let Some(tab) = self.tabs.get_mut(index) {
                        let mode = if tab.work_mode == requested {
                            WorkMode::Read
                        } else {
                            requested
                        };
                        tab.work_mode = mode;
                        self.tools_popover = mode == WorkMode::Tools;
                        if mode == WorkMode::Pages {
                            tab.pages.request_show();
                        } else {
                            tab.pages.request_dismiss();
                        }
                        if mode != WorkMode::Edit {
                            if let Some(session) = tab.text_session.take() {
                                let mut session = session;
                                session.end(&tab.actor);
                            }
                            tab.inspector.close();
                        }
                    }
                }
            }
            PdfToolbarAction::ShowInFinder => {
                if let Some(index) = self.active_tab {
                    if let Some(tab) = self.tabs.get(index) {
                        let path = tab.path.clone();
                        std::thread::spawn(move || {
                            let _ = std::process::Command::new("open").arg(path).status();
                        });
                    }
                }
            }
            PdfToolbarAction::Save => self.perform_action(Action::Save, ctx),
            PdfToolbarAction::Share => {
                if let Some(index) = self.active_tab {
                    let path = self.tabs[index].path.clone();
                    let _ = std::process::Command::new("open").arg("-a").arg("Mail").arg(path).status();
                    self.status = "Opened in Mail for sharing".to_owned();
                }
            }
        }
    }

    fn handle_work_toolbar_action(&mut self, action: WorkToolbarAction) {
        match action {
            WorkToolbarAction::Markup(tool) => {
                if let Some(index) = self.active_tab {
                    let tab = &mut self.tabs[index];
                    if let Some(reader) = tab.reader.as_mut() {
                        reader.set_markup_style(
                            tool,
                            tab.work_toolbar.markup_color(),
                            tab.work_toolbar.markup_width(),
                        );
                    }
                }
            }
            WorkToolbarAction::Edit(tool) => {
                use crate::workmode_toolbar::EditTool;
                if let Some(index) = self.active_tab {
                    if let Some(tab) = self.tabs.get_mut(index) {
                        match tool {
                            EditTool::Select => tab.inspector.close(),
                            EditTool::Text => tab.inspector.close(),
                            EditTool::Image => tab.inspector.close(),
                            EditTool::Link => tab.inspector.close(),
                        }
                    }
                }
            }
            WorkToolbarAction::FillSign(tool) => {
                if tool == crate::workmode_toolbar::FillSignTool::Signature {
                    self.signatures.open();
                }
                if let Some(index) = self.active_tab {
                    if let Some(reader) = self.tabs[index].reader.as_mut() {
                        reader.set_fill_sign_tool(tool);
                    }
                }
            }
            WorkToolbarAction::Pages(tool) => {
                use crate::workmode_toolbar::PagesTool;
                let Some(index) = self.active_tab else {
                    return;
                };
                let page_count = self.tabs[index]
                    .reader
                    .as_ref()
                    .map(|reader| reader.page_count())
                    .unwrap_or(0);
                if tool == PagesTool::Exit {
                    self.tabs[index].pages.request_dismiss();
                    self.tabs[index].work_mode = WorkMode::Read;
                    return;
                }
                let tab = &mut self.tabs[index];
                match tool {
                    PagesTool::Insert => {
                        let size = tab
                            .reader
                            .as_ref()
                            .and_then(|reader| reader.page_size(tab.pages.action_anchor(page_count)))
                            .unwrap_or(arc_pdf_model::Size::new(595.0, 842.0));
                        let actor = tab.actor.clone();
                        tab.pages.insert_page(&actor, page_count, size);
                    }
                    PagesTool::Append => {
                        let actor = tab.actor.clone();
                        if let Some(message) = tab.pages.append_file(&actor, page_count) {
                            self.status = message;
                        }
                    }
                    PagesTool::Rotate => {
                        let actor = tab.actor.clone();
                        tab.pages.rotate_selected(&actor);
                    }
                    PagesTool::Copy => {
                        let actor = tab.actor.clone();
                        tab.pages.copy_selected(&actor);
                    }
                    PagesTool::Paste => {
                        let actor = tab.actor.clone();
                        tab.pages.paste_after_anchor(&actor, page_count);
                    }
                    PagesTool::Extract => {
                        let actor = tab.actor.clone();
                        tab.pages.extract_selected(&actor);
                    }
                    PagesTool::Delete => {
                        let actor = tab.actor.clone();
                        tab.pages.delete_selected(&actor, page_count);
                    }
                    PagesTool::Exit => {}
                }
            }
            WorkToolbarAction::Tools(tool) => {
                use crate::batch_window::BatchTask;
                use crate::workmode_toolbar::ToolsTool;
                match tool {
                    ToolsTool::Batch => {
                        self.batch.present(None, Vec::new());
                        self.show_batch = true;
                    }
                    ToolsTool::Combine => {
                        self.batch.present(Some(BatchTask::Merge), Vec::new());
                        self.show_batch = true;
                    }
                    ToolsTool::Ocr => {
                        self.batch.present(Some(BatchTask::Ocr), Vec::new());
                        self.show_batch = true;
                    }
                    ToolsTool::Watermark => {
                        if let Some(index) = self.active_tab {
                            let tab = &self.tabs[index];
                            let current_page = tab
                                .reader
                                .as_ref()
                                .map(|reader| reader.current_page())
                                .unwrap_or(0);
                            let page_count = tab
                                .reader
                                .as_ref()
                                .map(|reader| reader.page_count())
                                .unwrap_or(0);
                            let document_id = tab.path.to_string_lossy().to_string();
                            self.watermark.open(current_page, page_count, document_id);
                        }
                    }
                    ToolsTool::Export => {
                        let Some(index) = self.active_tab else {
                            return;
                        };
                        let tab = &self.tabs[index];
                        let path = rfd::FileDialog::new()
                            .set_file_name(&tab.title)
                            .add_filter("PDF", &["pdf"])
                            .save_file();
                        if let Some(path) = path {
                            let mut rx = tab.actor.save(&path, Vec::new());
                            match rx.try_recv() {
                                Ok(Some(Ok(_))) => {
                                    self.status = format!("Exported to {}", path.display())
                                }
                                Ok(Some(Err(error))) => {
                                    self.status = format!("Export failed: {error}")
                                }
                                _ => self.status = "Exporting…".to_owned(),
                            }
                        }
                    }
                }
            }
        }
    }

    fn handle_library_action(&mut self, action: LibraryAction) {
        match action {
            LibraryAction::OpenPath(path) => self.open_document(path),
            LibraryAction::OpenFileDialog => self.open_file_dialog(),
            LibraryAction::BackToApp => self.show_document_view(),
            LibraryAction::BatchProcessing => {
                self.batch.present(None, Vec::new());
                self.show_batch = true;
            }
        }
    }

    fn show_document_view(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        self.active_tab = Some(self.active_tab.unwrap_or(0).min(self.tabs.len() - 1));
        self.view = View::Document;
        self.status = "Document".to_owned();
    }

    fn persist_reading_position(&self) {
        if let Some(index) = self.active_tab {
            if let Some(tab) = self.tabs.get(index) {
                if let Some(reader) = tab.reader.as_ref() {
                    let (page, offset) = reader.reading_position();
                    arc_pdf_library::update_reading_position(&tab.path, page, offset);
                }
            }
        }
    }

}

impl ArcPdfApp {
    fn persist_split(&self, frame: &mut eframe::Frame) {
        if let Some(storage) = frame.storage_mut() {
            eframe::set_value(storage, SPLIT_STORAGE_KEY, &self.split);
            storage.flush();
        }
    }
}

/// Only Command/Ctrl + physical mouse wheel zooms (pinch stays `Event::Zoom`).
/// macOS can deliver a zoom gesture together with stray `MouseWheel` events;
/// egui would otherwise scroll the reader at the same time as zooming it.
/// Keep zoom-modifier wheel events (egui derives `zoom_delta` from them) and
/// drop everything else on zoom frames.
///
/// Trackpad two-finger scrolling and its momentum phase are also reported as
/// `MouseWheel` events, even when Command is held. Strip the zoom modifier from
/// `Trackpad` / `Momentum` events so they always scroll instead of zooming.
fn filter_zoom_scroll_events(raw_input: &mut egui::RawInput) {
    use egui::{Event, MouseWheelSource};

    let zoom_modifier = |modifiers: Modifiers| modifiers.command || modifiers.ctrl;
    let is_mouse_wheel = |source: MouseWheelSource| {
        matches!(source, MouseWheelSource::Wheel | MouseWheelSource::Unknown)
    };
    let has_zoom_event = raw_input
        .events
        .iter()
        .any(|event| matches!(event, Event::Zoom(_)));

    let mut trackpad_scroll = false;
    for event in &mut raw_input.events {
        if let Event::MouseWheel {
            source,
            modifiers,
            ..
        } = event
        {
            if !is_mouse_wheel(*source) {
                trackpad_scroll = true;
                modifiers.command = false;
                modifiers.ctrl = false;
                modifiers.mac_cmd = false;
            }
        }
    }

    let zoom_active = has_zoom_event
        || raw_input.events.iter().any(|event| match event {
            Event::MouseWheel { modifiers, .. } => zoom_modifier(*modifiers),
            Event::ModifiersChanged(modifiers) => zoom_modifier(*modifiers) && !trackpad_scroll,
            _ => false,
        });
    if zoom_active {
        raw_input.events.retain(|event| match event {
            Event::MouseWheel { modifiers, .. } => !has_zoom_event && zoom_modifier(*modifiers),
            _ => true,
        });
    }
}

impl App for ArcPdfApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        filter_zoom_scroll_events(raw_input);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.persist_reading_position();
        eframe::set_value(storage, SPLIT_STORAGE_KEY, &self.split);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        crate::dock_reopen::clear_request();
        if let Some(index) = self.pending_close_tab.take() {
            self.request_close(false, false, vec![index], ctx);
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            if self.allow_close {
                self.persist_reading_position();
                #[cfg(not(target_os = "macos"))]
                crate::request_quit();
            } else {
                let indices = (0..self.tabs.len()).collect();
                self.request_close(true, false, indices, ctx);
                if self.close_prompt.is_some() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
            }
        }
        for action in self.actions.consume(ctx) {
            self.perform_action(action, ctx);
        }
        for action in crate::native_menu::take_actions() {
            self.handle_menu_action(action, ctx);
        }
        let mut watermark_status = None;
        if let Some(index) = self.active_tab {
            let tab = &mut self.tabs[index];
            watermark_status = self.watermark.poll(ctx, &tab.actor, tab.reader.as_mut());
        }
        if let Some(status) = watermark_status {
            self.status = status;
        }
        self.poll_tabs(ctx);
        self.aux_windows(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        window_chrome::sync_traffic_lights(frame, ui.ctx());
        if self.view == View::Library || self.tabs.is_empty() {
            let sidebar_width = self.split.animated_width(ui.ctx());
            self.sidebar_glass
                .sync(sidebar_width, frame, ui.visuals().dark_mode);
            let was_dragging = self.split.dragging;
            if let Some(action) = self.library.ui(ui, &mut self.split, !self.tabs.is_empty()) {
                self.handle_library_action(action);
            }
            if was_dragging && !self.split.dragging {
                self.persist_split(frame);
            }
            return;
        }
        let root = ui.max_rect();
        let index = self.active_tab.expect("PDF branch requires an active tab");
        // Advance the Pages transition before deriving this frame's layout:
        // otherwise the final dismiss frame still uses the stale
        // `pages_active == true` after `poll` deactivates the view, skipping
        // the reader and flashing a blank frame.
        self.tabs[index].pages.poll(ui.ctx());
        let pages_active = self.tabs[index].pages.is_active();
        let pages_dismissing = self.tabs[index].pages.dismissing();
        let pages_bg = crate::pages_view::pages_background(ui.visuals().dark_mode);
        // The toolbar is a floating pill over the grid, not a reserved band.
        const PAGES_TOOLBAR_HEIGHT: f32 = 62.0;
        let pages_toolbar_rect = Rect::from_min_max(
            Pos2::new(root.min.x, root.min.y + TITLEBAR_HEIGHT),
            Pos2::new(root.max.x, root.min.y + TITLEBAR_HEIGHT + PAGES_TOOLBAR_HEIGHT),
        );
        let pages_grid_rect = Rect::from_min_max(
            Pos2::new(root.min.x, root.min.y + TITLEBAR_HEIGHT),
            root.max,
        );
        let sidebar_open = self.split.open;
        // `sidebar_width` is the animated column width (content column follows
        // it). The panel itself keeps its full width and slides in/out from the
        // left edge so its content translates horizontally without resizing.
        let sidebar_full_width = self.split.width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        // Snap the animated boundary to whole physical pixels so the sliding
        // panel keeps a constant subpixel phase across frames; otherwise egui
        // text/textures and the native glass view snap independently and jitter.
        let ppp = ui.ctx().pixels_per_point();
        let sidebar_width = ((self.split.animated_width(ui.ctx()) * ppp).round() / ppp)
            .clamp(0.0, sidebar_full_width);
        let sidebar_x = root.min.x + sidebar_width - sidebar_full_width;
        let inspector_open = self.tabs[index].inspector.is_open();
        let inspector_width = self.tabs[index].inspector.animated_width(ui.ctx());
        self.sidebar_glass.sync_at(
            sidebar_width,
            sidebar_full_width,
            sidebar_x - root.min.x,
            frame,
            ui.visuals().dark_mode,
        );
        self.inspector_glass
            .sync(inspector_width, frame, ui.visuals().dark_mode);

        let content_min = Pos2::new(root.min.x + sidebar_width, root.min.y);
        let content_max = Pos2::new(root.max.x - inspector_width, root.max.y);
        let titlebar_rect = Rect::from_min_max(
            content_min,
            Pos2::new(content_max.x, root.min.y + TITLEBAR_HEIGHT),
        );
        let window_titlebar_rect = Rect::from_min_max(
            root.min,
            Pos2::new(root.max.x, root.min.y + TITLEBAR_HEIGHT),
        );
        // The document tab bar lives below the titlebar toolbar, inside the
        // content column between the left sidebar and the right inspector.
        let tab_bar_height = if !pages_active && self.tabs.len() > 1 {
            TAB_BAR_HEIGHT
        } else {
            0.0
        };
        let tab_bar_left = content_min.x.max(root.min.x + TRAFFIC_LIGHTS_WIDTH);
        let tab_bar_rect = Rect::from_min_max(
            Pos2::new(tab_bar_left, titlebar_rect.max.y),
            Pos2::new(content_max.x, titlebar_rect.max.y + tab_bar_height),
        );
        let content_rect = Rect::from_min_max(
            Pos2::new(content_min.x, tab_bar_rect.max.y),
            content_max,
        );
        crate::logger::layout_log_throttled(
            "pdf-layout",
            8,
            format_args!(
                "sidebar_open={sidebar_open} sidebar_w={sidebar_width:.3} sidebar_x={sidebar_x:.3} phys_x={:.3} panel_w={sidebar_full_width:.3} ppp={ppp:.2} content={content_rect:?} size={:?}",
                sidebar_x * ppp,
                content_rect.size()
            ),
        );
        if pages_active {
            // Avoid a seam between the closed sidebar column (native window
            // background) and the content column in Pages view.
            ui.painter()
                .rect_filled(root, 0.0, ui.visuals().panel_fill);
        }
        ui.painter()
            .rect_filled(content_rect, 0.0, ui.visuals().panel_fill);
        ui.painter()
            .rect_filled(titlebar_rect, 0.0, ui.visuals().panel_fill);
        if tab_bar_height > 0.0 {
            ui.painter()
                .rect_filled(tab_bar_rect, 0.0, ui.visuals().panel_fill);
            self.tab_strip(ui, tab_bar_rect);
        }

        if pages_active {
            // Backdrop for the top toolbar strip (full width: left panel +
            // content block), painted before the toolbar so the toolbar stays
            // visible on top of it.
            let mut pages_painter = ui.painter().clone();
            pages_painter.set_opacity(self.tabs[index].pages.overlay_opacity());
            pages_painter.rect_filled(window_titlebar_rect, 0.0, pages_bg);
        }
        let toolbar_output = {
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let icons = tab
                .pdf_icons
                .get_or_insert_with(|| PdfIcons::new(ui.ctx()));
            let left_inset = sidebar_width.max(TRAFFIC_LIGHTS_WIDTH) + 12.0;
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(window_titlebar_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    pdf_toolbar::toolbar(
                        ui,
                        icons,
                        &tab.title,
                        sidebar_width > 0.5,
                        tab.work_mode,
                        left_inset,
                    )
                },
            )
            .inner
        };
        let ctx = ui.ctx().clone();
        window_chrome::titlebar_gesture(
            &ctx,
            ui,
            "pdf_titlebar",
            &toolbar_output.blank_rects,
        );
        ui.advance_cursor_after_rect(titlebar_rect);

        if !pages_active && inspector_width > 0.5 {
            let inspector_rect = Rect::from_min_size(
                Pos2::new(content_max.x, root.min.y),
                Vec2::new(inspector_width, root.height()),
            );
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(inspector_rect)
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
                |ui| tab.inspector.ui(ui),
            );
        }
        let edit_active = self.tabs[index].work_mode == WorkMode::Edit;
        let edit_hint = if edit_active {
            use crate::workmode_toolbar::EditTool;
            match self.tabs[index].work_toolbar.edit_tool() {
                EditTool::Text => Some(InspectorPanel::Text),
                EditTool::Image => Some(InspectorPanel::Image),
                EditTool::Link => Some(InspectorPanel::Link),
                EditTool::Select => None,
            }
        } else {
            None
        };
        let ctx = ui.ctx().clone();
        {
            let tab = &mut self.tabs[index];
            let page_count = tab
                .reader
                .as_ref()
                .map(|reader| reader.page_count())
                .unwrap_or(0);
            let needs_show = tab.pages.needs_show();
            let needs_dismiss = tab.pages.needs_dismiss();
            if needs_show {
                if let Some(reader) = tab.reader.as_ref() {
                    tab.pages
                        .center_grid_on(reader.current_page(), pages_grid_rect, page_count);
                }
                let sources = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.visible_flight_sources())
                    .unwrap_or_default();
                let nav = &tab.nav;
                tab.pages.begin_show(&ctx, sources, pages_grid_rect, page_count, |page| {
                    nav.thumbnail(page)
                });
            } else if needs_dismiss {
                let sources = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.visible_flight_sources())
                    .unwrap_or_default();
                let nav = &tab.nav;
                tab.pages.begin_dismiss(&ctx, sources, pages_grid_rect, page_count, |page| {
                    nav.thumbnail(page)
                });
            }
            let pages_visible = tab.pages.is_active();
            let draw_reader = !pages_visible || tab.pages.dismissing();
            if draw_reader {
                if let Some(reader) = tab.reader.as_mut() {
                    reader.set_work_mode(tab.work_mode);
                    reader.set_edit_mode(edit_active, edit_hint);
                    if tab.work_mode == WorkMode::Markup {
                        reader.set_markup_style(
                            tab.work_toolbar.markup_tool(),
                            tab.work_toolbar.markup_color(),
                            tab.work_toolbar.markup_width(),
                        );
                    }
                    if tab.work_mode == WorkMode::FillSign {
                        reader.set_fill_sign_tool(tab.work_toolbar.fillsign_tool());
                    }
                    // Draw into the content column only; using the parent Ui
                    // lets FitWidth measure the whole window and paint pages
                    // over the expanded sidebar.
                    let actor = &tab.actor;
                    let path = &tab.path;
                    let reader_opacity = tab.pages.dismiss_reader_opacity();
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(content_rect)
                            .layout(egui::Layout::top_down(egui::Align::LEFT)),
                        |ui| {
                            ui.set_opacity(reader_opacity);
                            reader.draw(ui, actor, path);
                        },
                    );
                }
            }
            if pages_visible {
                let page_count = tab
                    .reader
                    .as_ref()
                    .map(|reader| reader.page_count())
                    .unwrap_or(0);
                let visible = crate::pages_view::visible_page_range(
                    pages_grid_rect,
                    tab.pages.scroll_offset(),
                    page_count,
                );
                tab.nav.request_thumbnails(&tab.actor, visible);
                let nav = &tab.nav;
                let output = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(pages_grid_rect)
                            .layout(egui::Layout::top_down(egui::Align::LEFT)),
                        |ui| {
                            tab.pages.ui(ui, pages_grid_rect, page_count, |page| {
                                nav.thumbnail(page)
                            })
                        },
                    )
                    .inner;
                if output.exit {
                    tab.pages.request_dismiss();
                    tab.work_mode = WorkMode::Read;
                }
                if let Some((from, to)) = output.drag_commit {
                    let actor = tab.actor.clone();
                    tab.pages.commit_move(&actor, from, to);
                }
                if !tab.pages.is_active() && tab.work_mode == WorkMode::Pages {
                    tab.work_mode = WorkMode::Read;
                }
            }
        }
        // Paint the sidebar after the Pages grid so it fades back in over the
        // grid during fly-out instead of popping in only after the transition.
        if (!pages_active || pages_dismissing) && sidebar_width > 0.5 {
            let sidebar_rect = Rect::from_min_size(
                Pos2::new(sidebar_x, root.min.y),
                Vec2::new(sidebar_full_width, root.height()),
            );
            let sidebar_opacity = if pages_dismissing {
                1.0 - self.tabs[index].pages.overlay_opacity()
            } else {
                1.0
            };
            crate::logger::layout_log_throttled(
                "sidebar-rect",
                8,
                format_args!(
                    "rect={sidebar_rect:?} opacity={sidebar_opacity:.3} pages_dismissing={pages_dismissing}"
                ),
            );
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let ai_mode = tab.sidebar_mode == SidebarMode::Ai;
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(sidebar_rect)
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
                |ui| {
                    ui.set_opacity(sidebar_opacity);
                    if pages_dismissing {
                        // Fade an opaque backdrop over the Pages grid only
                        // while the sidebar returns; otherwise keep the area
                        // transparent so the native glass shows through.
                        ui.painter()
                            .rect_filled(sidebar_rect, 0.0, ui.visuals().panel_fill);
                    }
                    if ai_mode {
                        let ctx = ui.ctx().clone();
                        tab.ai.ui(ui, &ctx);
                    } else {
                        tab.nav.ui(ui, &tab.actor, tab.reader.as_mut());
                    }
                },
            );
            if self.tabs[index].nav.take_collapse_request() {
                self.split.open = false;
            }
            if let Some((page, annot_index, contents, color, style)) =
                self.tabs[index].nav.take_annotation_panel_request()
            {
                self.tabs[index].nav.set_annotation_selected(Some((page, annot_index)));
                if let Some(reader) = self.tabs[index].reader.as_mut() {
                    reader
                        .overlays
                        .open_annotation(page, annot_index, style, contents, color);
                }
            }
            if self.tabs[index].nav.take_toggle_ai_request() {
                let ctx = ui.ctx().clone();
                self.handle_pdf_toolbar_action(PdfToolbarAction::ToggleAi, &ctx);
            }
        }
        let pending_panel = self.tabs[index]
            .reader
            .as_mut()
            .and_then(|reader| reader.take_inspector_panel());
        if let Some(panel) = pending_panel {
            self.tabs[index].inspector.open(panel);
        }
        let overlay_action = self.tabs[index].reader.as_mut().and_then(|reader| reader.pending_overlay_action.take());
        if let Some(action) = overlay_action {
            self.handle_overlay_action(action, index);
        }
        let text_click = self.tabs[index]
            .reader
            .as_mut()
            .and_then(|reader| reader.take_text_click());
        if let Some((page, point)) = text_click {
            let tab = &mut self.tabs[index];
            tab.pending_extract = Some((tab.actor.extract_text(arc_pdf_model::PageId(page as u32)), point));
        }

        // Paint the floating work-mode toolbar after the pages, otherwise the
        // page textures cover it even though the rect is inside content_rect.
        let work_toolbar_action = if self.tabs[index].work_mode != WorkMode::Read {
            let toolbar_rect = if pages_active {
                pages_toolbar_rect
            } else {
                Rect::from_min_max(
                    Pos2::new(content_min.x + 12.0, content_rect.min.y + 10.0),
                    Pos2::new(content_max.x - 12.0, content_rect.min.y + 52.0),
                )
            };
            let blur_source = self.tabs[index]
                .reader
                .as_ref()
                .and_then(|reader| {
                    reader
                        .visible_page_texture_at(Pos2::new(
                            (content_min.x + content_max.x) * 0.5,
                            content_rect.min.y + 90.0,
                        ))
                        .map(|(handle, rect)| (handle.id(), rect))
                });
            if let Some((texture_id, _)) = blur_source {
                crate::paint::cache_blur_source(texture_id);
            }
            let target_format = self.target_format;
            let tab = self.tabs.get_mut(index).expect("active tab must exist");
            let clipboard_ready = tab.pages.has_clipboard();
            tab.work_toolbar.set_pages_clipboard(clipboard_ready);
            tab.work_toolbar
                .set_pages_selected(tab.pages.selected_indices().len());
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(toolbar_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    crate::workmode_toolbar::ui(
                        ui,
                        toolbar_rect,
                        tab.work_mode,
                        &mut tab.work_toolbar,
                        blur_source,
                        target_format,
                    )
                },
            )
            .inner
        } else {
            None
        };

        if (!pages_active || pages_dismissing) && sidebar_open {
            let was_dragging = self.split.dragging;
            window_chrome::vertical_split(
                ui,
                "pdf-sidebar-resize",
                SplitEdge::Left,
                root.min.x + sidebar_width,
                root,
                &mut self.split.dragging,
                &mut self.split.width,
                SIDEBAR_MIN,
                SIDEBAR_MAX,
            );
            if was_dragging && !self.split.dragging {
                self.persist_split(frame);
            }
        }

        if !pages_active && inspector_open {
            let mut width = self.tabs[index].inspector.width();
            let mut dragging = self.tabs[index].inspector.is_dragging();
            window_chrome::vertical_split(
                ui,
                "pdf-inspector-resize",
                SplitEdge::Right,
                content_max.x,
                root,
                &mut dragging,
                &mut width,
                crate::inspector::INSPECTOR_MIN,
                crate::inspector::INSPECTOR_MAX,
            );
            let inspector = &mut self.tabs[index].inspector;
            inspector.set_dragging(dragging);
            inspector.set_width(width);
        }

        if let Some(action) = work_toolbar_action {
            self.handle_work_toolbar_action(action);
        }
        if let Some(action) = toolbar_output.action {
            self.handle_pdf_toolbar_action(action, ui.ctx());
        }
    }
}

fn urlencode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn canonical_pdf_path(path: PathBuf) -> Option<PathBuf> {
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
    {
        return None;
    }
    let canonical = std::fs::canonicalize(&path).unwrap_or(path);
    canonical.is_file().then_some(canonical)
}

fn is_pdf_argument(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, MouseWheelSource, MouseWheelUnit, TouchPhase};

    fn wheel_with(
        phase: TouchPhase,
        source: MouseWheelSource,
        modifiers: Modifiers,
    ) -> Event {
        Event::MouseWheel {
            unit: match source {
                MouseWheelSource::Wheel => MouseWheelUnit::Line,
                _ => MouseWheelUnit::Point,
            },
            delta: Vec2::new(0.0, -12.0),
            phase,
            source,
            modifiers,
        }
    }

    fn wheel(modifiers: Modifiers) -> Event {
        wheel_with(TouchPhase::Move, MouseWheelSource::Trackpad, modifiers)
    }

    fn frame(events: Vec<Event>) -> Vec<Event> {
        let mut input = egui::RawInput {
            time: Some(1.0),
            events,
            ..Default::default()
        };
        filter_zoom_scroll_events(&mut input);
        input.events
    }

    #[test]
    fn cmd_wheel_drops_trackpad_scroll_but_keeps_zoom_wheel() {
        let events = frame(vec![
            Event::ModifiersChanged(Modifiers::COMMAND),
            wheel_with(TouchPhase::Move, MouseWheelSource::Wheel, Modifiers::COMMAND),
            wheel(Modifiers::NONE),
        ]);
        assert_eq!(events.len(), 2);
        assert!(matches!(events[1], Event::MouseWheel { modifiers, .. } if modifiers.command));
    }

    #[test]
    fn pinch_zoom_drops_all_wheel_events() {
        let events = frame(vec![Event::Zoom(1.1), wheel(Modifiers::NONE)]);
        assert_eq!(events, vec![Event::Zoom(1.1)]);
    }

    #[test]
    fn plain_scroll_is_untouched() {
        let events = frame(vec![wheel(Modifiers::NONE)]);
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn command_trackpad_scroll_never_zooms() {
        for (phase, source) in [
            (TouchPhase::Start, MouseWheelSource::Trackpad),
            (TouchPhase::Move, MouseWheelSource::Trackpad),
            (TouchPhase::Start, MouseWheelSource::Momentum),
        ] {
            let events = frame(vec![
                Event::ModifiersChanged(Modifiers::COMMAND),
                wheel_with(phase, source, Modifiers::COMMAND),
            ]);
            assert_eq!(events.len(), 2, "{phase:?} {source:?}");
            assert!(
                matches!(events[1], Event::MouseWheel { modifiers, .. } if !modifiers.command && !modifiers.ctrl && !modifiers.mac_cmd),
                "{phase:?} {source:?}: {events:?}"
            );
        }
    }

    #[test]
    fn command_physical_mouse_wheel_zooms() {
        let events = frame(vec![
            Event::ModifiersChanged(Modifiers::COMMAND),
            wheel_with(
                TouchPhase::Move,
                MouseWheelSource::Wheel,
                Modifiers::COMMAND,
            ),
        ]);
        assert_eq!(events.len(), 2);
        assert!(matches!(events[1], Event::MouseWheel { modifiers, .. } if modifiers.command));
    }
}

pub fn initial_pdf_paths() -> Vec<PathBuf> {
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|path| is_pdf_argument(path))
        .filter_map(canonical_pdf_path)
        .collect()
}
